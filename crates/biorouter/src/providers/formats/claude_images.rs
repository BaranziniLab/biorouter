//! Prepare images for Claude on every replay, leaving the saved conversation intact.

use super::audience;
use crate::conversation::message::{Message, MessageContent, ToolResponse};
use base64::{prelude::BASE64_STANDARD, Engine};
use image::ImageFormat;
use imagesize::{ImageSize, ImageType};
use rmcp::model::{CallToolResult, Content, RawContent, RawImageContent, ResourceContents};
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::Cursor;

// https://platform.claude.com/docs/en/build-with-claude/vision#request-limits
const MANY_IMAGE_THRESHOLD: usize = 20;
// https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_Message.html
const BEDROCK_MAX_IMAGES: usize = 20;

struct Limits {
    max_edge: usize,
    max_base64: usize,
    images_left: usize,
    previews_left: usize,
}

impl Limits {
    fn anthropic(many: bool) -> Self {
        Self {
            max_edge: if many { 3_000 } else { 8_000 },
            max_base64: 10_000_000,
            images_left: usize::MAX,
            previews_left: 4,
        }
    }

    #[cfg(any(feature = "aws-providers", test))]
    fn bedrock(many: bool) -> Self {
        Self {
            max_base64: 5_000_000,
            images_left: BEDROCK_MAX_IMAGES,
            ..Self::anthropic(many)
        }
    }
}

// Claude's lower limit applies to every image in a request once it contains
// over 20 visual blocks. Bedrock counts documents as well.
fn visual_blocks(messages: &[Message], is_document: fn(&str) -> bool) -> (usize, usize) {
    let (mut images, mut documents) = (0, 0);
    for block in messages
        .iter()
        .filter(|m| m.is_agent_visible())
        .flat_map(|m| &m.content)
    {
        match block {
            MessageContent::Image(_) => images += 1,
            MessageContent::ToolResponse(ToolResponse {
                tool_result: Ok(result),
                ..
            }) => {
                for block in result.content.iter().filter(|b| audience::is_for_model(b)) {
                    match &block.raw {
                        RawContent::Image(_) => images += 1,
                        RawContent::Resource(r)
                            if matches!(&r.resource,
                                ResourceContents::TextResourceContents { uri, .. } if is_document(uri)
                            ) =>
                        {
                            documents += 1
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    (images, documents)
}

pub(super) fn anthropic(messages: &[Message]) -> impl Iterator<Item = Cow<'_, Message>> {
    let (images, _) = visual_blocks(messages, |_| false);
    request(messages, Limits::anthropic(images > MANY_IMAGE_THRESHOLD))
}

#[cfg(feature = "aws-providers")]
pub(super) fn bedrock(messages: &[Message]) -> impl Iterator<Item = Cow<'_, Message>> {
    let (images, documents) = visual_blocks(messages, |uri| {
        super::bedrock::document_name_and_format(uri).is_some()
    });
    let many = images.min(BEDROCK_MAX_IMAGES) + documents > MANY_IMAGE_THRESHOLD;
    request(messages, Limits::bedrock(many))
}

fn request(messages: &[Message], mut limits: Limits) -> impl Iterator<Item = Cow<'_, Message>> {
    // Spend the image and preview budgets on the most recent evidence first.
    // Keep only changed rows and emit them in the original order.
    let mut changed = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        if let Cow::Owned(replacement) = map_images(message, |image| {
            if limits.images_left == 0 {
                return omitted(&format!("newer images filled Bedrock's limit of {BEDROCK_MAX_IMAGES} images per request"));
            }
            limits.images_left -= 1;
            prepare(&image.data, &image.mime_type, &mut limits)
        }) {
            changed.push((index, replacement));
        }
    }
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.is_agent_visible())
        .map(move |(index, message)| {
            changed
                .pop_if(|(i, _)| *i == index)
                .map_or(Cow::Borrowed(message), |(_, replacement)| {
                    Cow::Owned(replacement)
                })
        })
}

enum Prepared {
    Original,
    Preview { data: String, note: String },
    Omitted(String),
}

impl Prepared {
    fn replacement<T>(
        self,
        image: impl FnOnce(String, &'static str) -> T,
        text: impl FnOnce(String) -> T,
    ) -> Option<Vec<T>> {
        match self {
            Self::Original => None,
            Self::Preview { data, note } => Some(vec![image(data, "image/png"), text(note)]),
            Self::Omitted(note) => Some(vec![text(note)]),
        }
    }
}

// Walk sibling blocks newest first too. Copy only when an image changes,
// without cloning the discarded base64 string.
fn rewrite<T: Clone>(
    blocks: &[T],
    mut replace: impl FnMut(&T) -> Option<Vec<T>>,
) -> Option<Vec<T>> {
    let mut changed = None;
    for (index, block) in blocks.iter().enumerate().rev() {
        if let Some(replacement) = replace(block) {
            changed
                .get_or_insert_with(|| {
                    blocks[index + 1..]
                        .iter()
                        .rev()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .extend(replacement.into_iter().rev());
        } else if let Some(output) = &mut changed {
            output.push(block.clone());
        }
    }
    if let Some(output) = &mut changed {
        output.reverse();
    }
    changed
}

fn map_images(
    message: &Message,
    mut prepare: impl FnMut(&RawImageContent) -> Prepared,
) -> Cow<'_, Message> {
    if !message.is_agent_visible() {
        return Cow::Borrowed(message);
    }
    let content = rewrite(&message.content, |block| match block {
        MessageContent::Image(image) => {
            prepare(image).replacement(MessageContent::image, MessageContent::text)
        }
        MessageContent::ToolResponse(tool) => {
            let result = tool.tool_result.as_ref().ok()?;
            let content = rewrite(&result.content, |block| match &block.raw {
                RawContent::Image(image) if audience::is_for_model(block) => {
                    prepare(image).replacement(Content::image, Content::text)
                }
                _ => None,
            })?;
            Some(vec![MessageContent::ToolResponse(ToolResponse {
                id: tool.id.clone(),
                metadata: tool.metadata.clone(),
                tool_result: Ok(CallToolResult {
                    content,
                    structured_content: result.structured_content.clone(),
                    is_error: result.is_error,
                    meta: result.meta.clone(),
                }),
            })])
        }
        _ => None,
    });
    match content {
        None => Cow::Borrowed(message),
        Some(content) => Cow::Owned(Message {
            id: message.id.clone(),
            role: message.role.clone(),
            created: message.created,
            metadata: message.metadata.clone(),
            content,
        }),
    }
}

pub(crate) fn without_rejected_images<'a>(
    message: &'a Message,
    rejected: &HashSet<blake3::Hash>,
) -> Cow<'a, Message> {
    if rejected.is_empty() {
        return Cow::Borrowed(message);
    }
    map_images(message, |image| {
        if rejected.contains(&blake3::hash(image.data.as_bytes())) {
            Prepared::Omitted("[Image omitted after the model rejected it.]".into())
        } else {
            Prepared::Original
        }
    })
}

const ADVICE: &str = "Continue with the available evidence. For missing details, use a crop or \
                      smaller viewport. Do not repeat the same tool call or guess unseen content.";

fn omitted(reason: &str) -> Prepared {
    Prepared::Omitted(format!(
        "[Biorouter omitted an image because {reason}. {ADVICE}]"
    ))
}

fn prepare(data: &str, mime: &str, limits: &mut Limits) -> Prepared {
    let expected = match mime {
        "image/png" => ImageType::Png,
        "image/jpeg" | "image/jpg" => ImageType::Jpeg,
        "image/gif" => ImageType::Gif,
        "image/webp" => ImageType::Webp,
        _ => return omitted("Claude needs PNG, JPEG, GIF or WebP"),
    };
    let over_bytes = data.len() > limits.max_base64;
    if data.len() > 12_000_000 {
        return omitted("its encoded size exceeds the provider limit");
    }
    let Ok(bytes) = BASE64_STANDARD.decode(data) else {
        return omitted("its base64 encoding is invalid");
    };
    let mut reader = Cursor::new(&bytes);
    let Ok(kind) = imagesize::reader_type(&mut reader) else {
        return omitted("its image header is missing or unrecognized");
    };
    if kind != expected {
        return omitted("its format differs from its declared type");
    }
    let Ok(size @ ImageSize { width, height }) = kind.reader_size(&mut reader) else {
        return omitted("its dimensions could not be read");
    };
    if width == 0 || height == 0 {
        return omitted("its dimensions are invalid");
    }
    let reason = if width.max(height) > limits.max_edge {
        format!(
            "{width}x{height} exceeds the {} pixel limit per side",
            limits.max_edge
        )
    } else if over_bytes {
        format!(
            "its encoded size exceeds the {} byte limit",
            limits.max_base64
        )
    } else {
        return Prepared::Original;
    };
    let Some(png) = preview(&bytes, kind, size, &mut limits.previews_left) else {
        return omitted(&reason);
    };
    if base64::encoded_len(png.len(), true).is_none_or(|len| len > limits.max_base64) {
        return omitted(&reason);
    }
    Prepared::Preview {
        data: BASE64_STANDARD.encode(png),
        note: format!("[Biorouter supplied a reduced preview because {reason}. {ADVICE}]"),
    }
}

fn preview(
    bytes: &[u8],
    kind: ImageType,
    size: ImageSize,
    previews_left: &mut usize,
) -> Option<Vec<u8>> {
    // Bound work before entering a pixel decoder, including for compressed screenshots.
    if size.width.saturating_mul(size.height) > 20_000_000 || size.width.max(size.height) > 32_768 {
        return None;
    }
    let format = match kind {
        ImageType::Png => ImageFormat::Png,
        ImageType::Jpeg => ImageFormat::Jpeg,
        _ => return None,
    };
    *previews_left = previews_left.checked_sub(1)?;
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(size.width as u32);
    limits.max_image_height = Some(size.height as u32);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let mut reader = image::io::Reader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let edge = image.width().max(image.height()).min(1_568);
    let mut png = Cursor::new(Vec::new());
    image
        .thumbnail(edge, edge)
        .write_to(&mut png, ImageFormat::Png)
        .ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::Role;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> String {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        BASE64_STANDARD.encode(bytes.into_inner())
    }

    #[test]
    fn only_visible_images_and_wire_documents_count_toward_the_lower_limit() {
        let wide = encoded(3_001, 2, ImageFormat::Png);
        let small = encoded(2, 2, ImageFormat::Png);
        let mut result = vec![Content::image(&small, "image/png"); 19];
        result.push(Content::image("private!", "image/png").with_audience(vec![Role::User]));
        result.push(Content::embedded_text("str:///page.md", "document"));
        let mut history = vec![
            Message::user()
                .with_image("private!", "image/png")
                .with_visibility(true, false),
            Message::user().with_image(&wide, "image/png"),
            Message::user().with_tool_response("call", Ok(CallToolResult::success(result))),
        ];
        assert_eq!(anthropic(&history).count(), 2);
        assert!(anthropic(&history).all(|m| matches!(m, Cow::Borrowed(_))));
        #[cfg(feature = "aws-providers")]
        assert!(matches!(bedrock(&history).next(), Some(Cow::Owned(_))));

        history.push(Message::user().with_image(&small, "image/png"));
        let wire = super::super::anthropic::format_messages(&history);
        assert_ne!(wire[0]["content"][0]["source"]["data"], wide);
        assert!(wire[0]["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains("3000"));
        assert_eq!(
            wire[1]["content"][0]["content"].as_array().unwrap().len(),
            20
        );
    }

    #[cfg(feature = "aws-providers")]
    #[test]
    fn bedrock_keeps_the_last_twenty_visible_images_across_turns_and_results() {
        use aws_sdk_bedrockruntime::types::{ContentBlock, ImageSource, ToolResultContentBlock};

        let small = encoded(2, 2, ImageFormat::Png);
        let latest = encoded(3_001, 2, ImageFormat::Png);
        let mut result = vec![Content::image(&small, "image/png"); 20];
        result.push(Content::image("private!", "image/png").with_audience(vec![Role::User]));
        result.push(Content::text("retained"));
        let history = [
            Message::user().with_image(&small, "image/png"),
            Message::user().with_tool_response("call", Ok(CallToolResult::success(result))),
            Message::user().with_image(&latest, "image/png"),
            Message::user()
                .with_image("private!", "image/png")
                .with_visibility(true, false),
        ];
        let wire =
            super::super::bedrock::to_bedrock_messages("us.anthropic.claude-opus-5-5", &history)
                .unwrap();
        assert_eq!(wire.len(), 3);
        assert!(
            matches!(&wire[0].content[0], ContentBlock::Text(note) if note.contains("20 images"))
        );
        let result = wire[1].content[0].as_tool_result().unwrap();
        assert_eq!(result.tool_use_id, "call");
        assert!(
            matches!(&result.content[0], ToolResultContentBlock::Text(note) if note.contains("20 images"))
        );
        assert_eq!(result.content.iter().filter(|b| b.is_image()).count(), 19);
        assert_eq!(result.content[20].as_text().unwrap(), "retained");
        let newest = wire[2].content[0].as_image().unwrap();
        let Some(ImageSource::Bytes(bytes)) = &newest.source else {
            panic!("missing image bytes")
        };
        assert_eq!(BASE64_STANDARD.encode(bytes.as_ref()), latest);
    }

    #[test]
    fn anthropic_canonicalizes_the_jpg_alias_in_both_locations() {
        let jpeg = encoded(2, 2, ImageFormat::Jpeg);
        let history = [
            Message::user().with_image(&jpeg, "image/jpg"),
            Message::user().with_tool_response(
                "call",
                Ok(CallToolResult::success(vec![Content::image(
                    &jpeg,
                    "image/jpg",
                )])),
            ),
        ];
        let wire = super::super::anthropic::format_messages(&history);
        for image in [&wire[0]["content"][0], &wire[1]["content"][0]["content"][0]] {
            assert_eq!(image["source"]["media_type"], "image/jpeg");
            assert_eq!(image["source"]["data"], jpeg);
        }
    }

    #[test]
    fn a_rejected_image_is_removed_only_from_visible_matching_blocks() {
        let image = Content::image("aW1hZ2U=", "image/png");
        let hidden = image.clone().with_audience(vec![Role::User]);
        let sibling = Content::image("c2libGluZw==", "image/png");
        let message = Message::user()
            .with_image("aW1hZ2U=", "image/png")
            .with_tool_response(
                "pair",
                Ok(CallToolResult::success(vec![
                    hidden.clone(),
                    Content::text("useful result"),
                    image,
                    sibling.clone(),
                ])),
            );
        let rejected = HashSet::from([blake3::hash(b"aW1hZ2U=")]);
        let repaired = without_rejected_images(&message, &rejected);
        let note = "[Image omitted after the model rejected it.]";
        assert_eq!(repaired.content[0], MessageContent::text(note));
        let tool = repaired.content[1].as_tool_response().unwrap();
        assert_eq!(tool.id, "pair");
        assert_eq!(
            tool.tool_result.as_ref().unwrap().content,
            [
                hidden,
                Content::text("useful result"),
                Content::text(note),
                sibling
            ]
        );
        assert!(matches!(message.content[0], MessageContent::Image(_)));
        assert!(matches!(
            without_rejected_images(&repaired, &rejected),
            Cow::Borrowed(_)
        ));
        let private = message.with_visibility(true, false);
        assert!(matches!(
            without_rejected_images(&private, &rejected),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn previews_go_to_the_four_most_recent_oversized_images() {
        let large = encoded(1, 8_001, ImageFormat::Png);
        let valid = encoded(2, 2, ImageFormat::Png);
        let mut result = vec![Content::image(&large, "image/png"); 4];
        result.push(Content::image(&valid, "image/png"));
        let history = [
            Message::user().with_image(&large, "image/png"),
            Message::user().with_tool_response("call", Ok(CallToolResult::success(result))),
            Message::user().with_image(large, "image/png"),
        ];
        let messages = anthropic(&history).collect::<Vec<_>>();
        assert!(messages[0].as_concat_text().contains("omitted"));
        assert!(messages[2].as_concat_text().contains("preview"));
        let tool = messages[1].content[0].as_tool_response().unwrap();
        let blocks = &tool.tool_result.as_ref().unwrap().content;
        assert_eq!(blocks.len(), 8);
        assert!(matches!(&blocks[0].raw, RawContent::Text(t) if t.text.contains("omitted")));
        for pair in blocks[1..7].chunks_exact(2) {
            assert!(matches!(pair[0].raw, RawContent::Image(_)));
            assert!(matches!(&pair[1].raw, RawContent::Text(t) if t.text.contains("preview")));
        }
        assert_eq!(blocks[7], Content::image(valid, "image/png"));
    }

    #[test]
    fn previews_only_images_beyond_the_edge_limit() {
        for (mut limits, edge) in [
            (Limits::bedrock(false), 8_000),
            (Limits::anthropic(true), 3_000),
        ] {
            let at_limit = encoded(edge, 8, ImageFormat::Png);
            assert!(matches!(
                prepare(&at_limit, "image/png", &mut limits),
                Prepared::Original
            ));
            for (width, height, format, mime) in [
                (edge + 1, 8, ImageFormat::Png, "image/png"),
                (8, edge + 1, ImageFormat::Jpeg, "image/jpeg"),
            ] {
                let original = encoded(width, height, format);
                let Prepared::Preview { data, note } = prepare(&original, mime, &mut limits) else {
                    panic!("expected a preview for {width}x{height}");
                };
                let png = BASE64_STANDARD.decode(data).unwrap();
                let image = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
                assert!(image.width().max(image.height()) <= edge);
                assert_eq!(image.width() > image.height(), width > height);
                assert!(note.contains(&format!("{width}x{height}")));
                assert!(note.contains("crop"));
            }
        }
    }

    #[test]
    fn oversized_gif_and_webp_need_no_pixel_decoder() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(8_001_u16.to_le_bytes());
        gif.extend([1, 0, 0, 0, 0]);
        let mut webp = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        webp.extend([0, 0, 0]);
        webp.extend(&8_000_u32.to_le_bytes()[..3]);
        for (header, mime) in [(gif, "image/gif"), (webp, "image/webp")] {
            let data = BASE64_STANDARD.encode(header);
            let Prepared::Omitted(note) = prepare(&data, mime, &mut Limits::bedrock(false)) else {
                panic!("expected an omission for {mime}");
            };
            assert!(note.contains("8001"));
        }
    }

    #[test]
    fn rejects_unsafe_or_broken_images_without_copying_input_into_the_note() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend(8_001_u32.to_be_bytes());
        header.extend(1_u32.to_be_bytes());
        let truncated = BASE64_STANDARD.encode(&header);
        header[16..24].fill(0xff);
        let huge = BASE64_STANDARD.encode(header);
        for (data, mime) in [
            (truncated.as_str(), "image/png"),
            (huge.as_str(), "image/png"),
            ("secret?", "image/jpeg"),
            ("aW1hZ2U=", "image/png"),
            ("iVBORw0KGgo=", "image/png"),
            ("aW1hZ2U=", "image/secret"),
        ] {
            let Prepared::Omitted(note) = prepare(data, mime, &mut Limits::bedrock(false)) else {
                panic!("expected an omission");
            };
            assert!(!note.contains("secret"));
            assert!(!note.contains(data));
            assert!(note.contains("crop"));
        }
    }

    #[test]
    fn checks_base64_size_on_both_input_and_preview() {
        let data = encoded(3, 2, ImageFormat::Png);
        let mut limits = Limits::bedrock(true);
        assert_eq!(limits.max_base64, 5_000_000);
        assert_eq!(limits.max_edge, 3_000);
        assert_eq!(Limits::anthropic(false).max_base64, 10_000_000);
        limits.max_base64 = data.len();
        assert!(matches!(
            prepare(&data, "image/png", &mut limits),
            Prepared::Original
        ));
        limits.max_base64 = 1;
        assert!(matches!(
            prepare(&data, "image/png", &mut limits),
            Prepared::Omitted(_)
        ));
    }
}
