use lopdf::{content::Content as PdfContent, Dictionary, Document, Object, ObjectId, Stream};
use rmcp::model::{Content, ErrorCode, ErrorData};
use std::collections::HashSet;
use std::{fs, path::Path};

mod picture;

/// The longest part of an image file name a document may choose.
const MAX_IMAGE_LABEL_CHARS: usize = 64;

/// The file an image is saved as. The document names its own images, so only
/// letters, digits, `-` and `_` of that name are kept: the result is one
/// plain file name, never a path.
fn image_file_name(page: u32, object: u32, name: &[u8], extension: &str) -> String {
    let label: String = String::from_utf8_lossy(name)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_IMAGE_LABEL_CHARS)
        .collect();
    let label = if label.is_empty() { "image" } else { &label };
    format!("page{page}_obj{object}_{label}{extension}")
}

/// Async wrapper: PDF parsing (lopdf load + full content-stream decode +
/// image writes) is entirely synchronous CPU/IO work, so run it on a blocking
/// thread instead of stalling a tokio worker for the whole parse.
pub async fn pdf_tool(
    path: &str,
    operation: &str,
    cache_dir: &Path,
) -> Result<Vec<Content>, ErrorData> {
    let path = path.to_string();
    let operation = operation.to_string();
    let cache_dir = cache_dir.to_path_buf();
    process_pdf(move || pdf_tool_blocking(&path, &operation, &cache_dir)).await
}

pub(super) async fn process_pdf(
    work: impl FnOnce() -> Result<Vec<Content>, ErrorData> + Send + 'static,
) -> Result<Vec<Content>, ErrorData> {
    tokio::task::spawn_blocking(work).await.map_err(|e| {
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            format!("PDF processing task failed: {}", e),
            None,
        )
    })?
}

fn pdf_tool_blocking(
    path: &str,
    operation: &str,
    cache_dir: &Path,
) -> Result<Vec<Content>, ErrorData> {
    // Open and parse the PDF file
    let doc = Document::load(path).map_err(|e| {
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            format!("Failed to open PDF file: {}", e),
            None,
        )
    })?;

    let result = match operation {
        "extract_text" => extract_text(&doc),
        "extract_images" => extract_images(&doc, &cache_dir.join("pdf_images"))?,
        _ => {
            return Err(ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                format!(
                    "Invalid operation: {}. Valid operations are: 'extract_text', 'extract_images'",
                    operation
                ),
                None,
            ))
        }
    };

    Ok(vec![Content::text(result)])
}

/// Save every image the pages use, and say which could not be saved. An image that is left out
/// without a word reads as "this PDF has no images", which is what a scan used to answer.
fn extract_images(doc: &Document, folder: &Path) -> Result<String, ErrorData> {
    fs::create_dir_all(folder).map_err(|e| {
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            format!("Failed to create image cache directory: {}", e),
            None,
        )
    })?;

    let mut saved = Vec::new();
    let mut left = Vec::new();
    for (page, page_id) in doc.get_pages() {
        for image in page_images(doc, page_id) {
            match picture::read(doc, image.stream) {
                Ok(picture) => {
                    let path = folder.join(image_file_name(
                        page,
                        image.object,
                        image.name,
                        picture.extension,
                    ));
                    fs::write(&path, &picture.bytes).map_err(|e| {
                        ErrorData::new(
                            ErrorCode::INTERNAL_ERROR,
                            format!("Failed to write image: {}", e),
                            None,
                        )
                    })?;
                    saved.push(format!(
                        "Saved image to: {} ({}x{}, {} bits per component)",
                        path.display(),
                        picture.width,
                        picture.height,
                        picture.bits
                    ));
                }
                Err(why) => left.push(format!("page {page}: {why}")),
            }
        }
    }

    let mut answer = match (saved.len(), left.is_empty()) {
        (0, true) => return Ok("No images found in PDF".to_string()),
        (0, false) => "No image in this PDF could be saved as a picture.".to_string(),
        (count, _) => format!("Found {count} images:\n{}", saved.join("\n")),
    };
    if !left.is_empty() {
        answer.push_str(&format!(
            "\n\nNot saved, so not read:\n{}\nTell the person which pages these are.",
            left.join("\n")
        ));
    }
    Ok(answer)
}

pub(super) fn extract_text_from_bytes(bytes: &[u8]) -> Result<Vec<Content>, ErrorData> {
    let doc = Document::load_mem(bytes).map_err(|error| {
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            format!("Failed to parse PDF file: {error}"),
            None,
        )
    })?;
    Ok(vec![Content::text(extract_text(&doc))])
}

/// How deep a page's drawings may nest. A real page stays within three.
const MAX_NESTING: usize = 8;

/// How many reused drawings are read for one page. Drawings that each use the next one many times
/// would otherwise never end.
const MAX_DRAWINGS: usize = 2_000;

/// `key` of `dict`, wherever it is stored.
fn entry<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    doc.dereference(dict.get(key).ok()?)
        .ok()
        .map(|(_, object)| object)
}

fn dictionary<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    entry(doc, dict, key)?.as_dict().ok()
}

/// A page's resources: its own, or the ones it inherits.
fn page_resources(doc: &Document, page_id: ObjectId) -> Option<&Dictionary> {
    let mut node = doc.get_dictionary(page_id).ok()?;
    for _ in 0..64 {
        if let Some(resources) = dictionary(doc, node, b"Resources") {
            return Some(resources);
        }
        node = dictionary(doc, node, b"Parent")?;
    }
    None
}

struct PageImage<'a> {
    object: u32,
    name: &'a [u8],
    stream: &'a Stream,
}

/// The images a page can draw, also those inside a drawing it reuses.
fn page_images(doc: &Document, page_id: ObjectId) -> Vec<PageImage<'_>> {
    fn collect<'a>(
        doc: &'a Document,
        resources: &'a Dictionary,
        depth: usize,
        seen: &mut HashSet<ObjectId>,
        images: &mut Vec<PageImage<'a>>,
    ) {
        let Some(objects) = dictionary(doc, resources, b"XObject") else {
            return;
        };
        for (name, object) in objects.iter() {
            let Ok((Some(id), object)) = doc.dereference(object) else {
                continue;
            };
            let Ok(stream) = object.as_stream() else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            match subtype(doc, stream) {
                Some(b"Image") => images.push(PageImage {
                    object: id.0,
                    name,
                    stream,
                }),
                Some(b"Form") if depth < MAX_NESTING => {
                    if let Some(own) = dictionary(doc, &stream.dict, b"Resources") {
                        collect(doc, own, depth + 1, seen, images);
                    }
                }
                _ => {}
            }
        }
    }
    let mut images = Vec::new();
    if let Some(resources) = page_resources(doc, page_id) {
        collect(doc, resources, 0, &mut HashSet::new(), &mut images);
    }
    images
}

fn subtype<'a>(doc: &'a Document, stream: &'a Stream) -> Option<&'a [u8]> {
    entry(doc, &stream.dict, b"Subtype")?.as_name().ok()
}

/// A page's drawing instructions. A page may keep them in several streams, which read as one with
/// a space between them.
fn page_content(doc: &Document, page_id: ObjectId) -> Option<PdfContent> {
    let mut bytes = Vec::new();
    for id in doc.get_page_contents(page_id) {
        let stream = doc.get_object(id).ok()?.as_stream().ok()?;
        bytes.extend(stream.get_plain_content().ok()?);
        bytes.push(b'\n');
    }
    PdfContent::decode(&bytes).ok()
}

/// What reading one page's text came to.
#[derive(Default)]
struct PageText {
    text: String,
    /// The page draws text this tool cannot turn into characters.
    unreadable: bool,
    drawings: usize,
}

impl PageText {
    fn push(&mut self, bytes: &[u8]) {
        // A font can number its letters its own way, two bytes each. Read as characters those are
        // control characters and wrong letters, so they are left out and said to be unread: a
        // number that is wrong is worse than one that is missing.
        match std::str::from_utf8(bytes) {
            Ok(text) if !text.contains(|c: char| c.is_control() && !c.is_whitespace()) => {
                self.text.push_str(text)
            }
            _ => self.unreadable = true,
        }
    }

    fn read(
        &mut self,
        doc: &Document,
        content: PdfContent,
        resources: Option<&Dictionary>,
        depth: usize,
    ) {
        for operation in content.operations {
            match operation.operator.as_ref() {
                // Show text; `'` and `"` first go to the next line.
                "Tj" | "'" | "\"" => {
                    if operation.operator != "Tj" {
                        self.text.push('\n');
                    }
                    if let Some(Object::String(bytes, _)) = operation.operands.last() {
                        self.push(bytes);
                    }
                    self.text.push(' ');
                }
                // Show text with positioning
                "TJ" => {
                    if let Some(Object::Array(ref arr)) = operation.operands.first() {
                        let mut last_was_text = false;
                        for element in arr {
                            match element {
                                Object::String(ref bytes, _) => {
                                    if last_was_text {
                                        self.text.push(' ');
                                    }
                                    self.push(bytes);
                                    last_was_text = true;
                                }
                                // Large negative offsets often indicate word spacing
                                Object::Integer(offset) if *offset < -100 => {
                                    self.text.push(' ');
                                    last_was_text = false;
                                }
                                Object::Real(offset) if *offset < -100.0 => {
                                    self.text.push(' ');
                                    last_was_text = false;
                                }
                                _ => {}
                            }
                        }
                        self.text.push(' ');
                    }
                }
                // A drawing used by name, which can hold text of its own.
                "Do" if depth < MAX_NESTING => {
                    let form = (|| {
                        let name = operation.operands.first()?.as_name().ok()?;
                        let objects = dictionary(doc, resources?, b"XObject")?;
                        let stream = entry(doc, objects, name)?.as_stream().ok()?;
                        (subtype(doc, stream)? == b"Form").then_some(stream)
                    })();
                    if let Some(form) = form {
                        if self.drawings == MAX_DRAWINGS {
                            self.unreadable = true;
                            return;
                        }
                        self.drawings += 1;
                        let own = dictionary(doc, &form.dict, b"Resources").or(resources);
                        match form
                            .get_plain_content()
                            .and_then(|bytes| PdfContent::decode(&bytes))
                        {
                            Ok(content) => self.read(doc, content, own, depth + 1),
                            Err(_) => self.unreadable = true,
                        }
                    }
                }
                _ => (), // Ignore other operators
            }
        }
    }
}

/// `2-4, 7`: the pages, in order, runs shortened.
fn page_list(pages: &[u32]) -> String {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &page in pages {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == page => *last = page,
            _ => runs.push((page, page)),
        }
    }
    let runs: Vec<String> = runs
        .into_iter()
        .map(|(first, last)| match first == last {
            true => first.to_string(),
            false => format!("{first}-{last}"),
        })
        .collect();
    runs.join(", ")
}

fn extract_text(doc: &Document) -> String {
    let mut text = String::new();
    let (mut scans, mut unreadable) = (Vec::new(), Vec::new());
    let mut any = false;

    for (page_num, page_id) in doc.get_pages() {
        text.push_str(&format!("Page {}:\n", page_num));

        let mut page = PageText::default();
        match page_content(doc, page_id) {
            Some(content) => page.read(doc, content, page_resources(doc, page_id), 0),
            None => page.unreadable = true,
        }
        if !page.text.trim().is_empty() {
            any = true;
            text.push_str(&page.text);
            if page.unreadable {
                unreadable.push(page_num);
                text.push_str("\n[some text on this page could not be read]");
            }
        } else if page.unreadable {
            unreadable.push(page_num);
            text.push_str("[the text on this page could not be read]");
        } else if !page_images(doc, page_id).is_empty() {
            scans.push(page_num);
            text.push_str("[no text layer; this page is an image]");
        } else {
            text.push_str("[no text on this page]");
        }
        text.push('\n');
    }

    // What was not read comes first, where a long answer that is cut short still shows it.
    let mut notes = Vec::new();
    if !scans.is_empty() {
        notes.push(format!(
            "No text layer on page {}: a scan or a picture, so its words and numbers were not read. \
             To read it, run extract_images and look at each saved picture with an image tool such \
             as image_processor.",
            page_list(&scans)
        ));
    }
    if !unreadable.is_empty() {
        notes.push(format!(
            "Text on page {} is stored in a way this tool cannot read, or only in part.",
            page_list(&unreadable)
        ));
    }
    if !notes.is_empty() {
        notes.push(
            "If a page cannot be read, tell the person which one. Do not guess what it says."
                .to_string(),
        );
    }

    let mut answer = if any {
        "Extracted text from PDF:\n\n".to_string()
    } else {
        "No text found in PDF\n\n".to_string()
    };
    if !notes.is_empty() {
        answer.push_str(&notes.join(" "));
        answer.push_str("\n\n");
    }
    answer.push_str(&text);
    answer
}

/// Write a one-page PDF whose single image is named `name` in the page's
/// resources. The name is the document's own choice. Shared with the
/// server's own tests.
#[cfg(test)]
pub(super) fn pdf_with_an_image_named(name: &[u8], path: &Path) {
    use lopdf::dictionary;

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let image_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 1,
            "Height" => 1,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![0x7f],
    ));
    let mut xobjects = Dictionary::new();
    xobjects.set(name.to_vec(), Object::Reference(image_id));
    let resources_id = doc.add_object(dictionary! { "XObject" => xobjects });
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Resources" => resources_id,
        "MediaBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(path).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn test_pdf_text_extraction() {
        let test_pdf_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/webdocuments/tests/data/test.pdf");
        let cache_dir = tempfile::tempdir().unwrap().keep();

        println!("Testing text extraction from: {}", test_pdf_path.display());

        let result = pdf_tool(test_pdf_path.to_str().unwrap(), "extract_text", &cache_dir).await;

        assert!(result.is_ok(), "PDF text extraction should succeed");
        let content = result.unwrap();
        assert!(!content.is_empty(), "Extracted text should not be empty");
        let text = content[0].as_text().unwrap();
        println!("Extracted text:\n{}", text.text);
        assert!(text.text.contains("Page 1"), "Should contain page marker");
        assert!(
            text.text.contains("This is a test PDF"),
            "Should contain expected test content"
        );
    }

    #[tokio::test]
    async fn test_pdf_image_extraction() {
        let test_pdf_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/webdocuments/tests/data/test_image.pdf");
        let cache_dir = tempfile::tempdir().unwrap().keep();

        println!("Testing image extraction from: {}", test_pdf_path.display());

        // Now try image extraction
        let result = pdf_tool(
            test_pdf_path.to_str().unwrap(),
            "extract_images",
            &cache_dir,
        )
        .await;

        println!("Image extraction result: {:?}", result);
        assert!(result.is_ok(), "PDF image extraction should succeed");
        let content = result.unwrap();
        assert!(
            !content.is_empty(),
            "Image extraction result should not be empty"
        );
        let text = content[0].as_text().unwrap();
        println!("Extracted content: {}", text.text);

        // Should either find images or explicitly state none were found
        assert!(
            text.text.contains("Saved image to:") || text.text.contains("No images found"),
            "Should either save images or report none found"
        );

        // If we found images, verify they exist
        if text.text.contains("Saved image to:") {
            // Extract the file path from the output
            let file_path = text
                .text
                .lines()
                .find(|line| line.contains("Saved image to:"))
                .and_then(|line| line.split(": ").nth(1))
                .and_then(|path| path.split(" (").next())
                .expect("Should have a valid file path");

            println!("Verifying image file exists: {}", file_path);
            assert!(PathBuf::from(file_path).exists(), "Image file should exist");
        }
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// A document names its own images, and a name can say `../`. The file
    /// written for it is one plain name inside the image folder, and nothing
    /// lands beside the cache.
    #[tokio::test]
    async fn an_image_name_from_the_document_stays_inside_the_image_folder() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"../escaped", &pdf);
        let cache = root.join("cache");

        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await;

        let text = result.expect("the image is saved")[0]
            .as_text()
            .unwrap()
            .text
            .clone();
        assert!(text.contains("Saved image to:"), "{text}");
        let written = names_in(&cache.join("pdf_images"));
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(written[0].starts_with("page1_obj"), "{written:?}");
        assert!(
            !written[0].contains(['/', '\\']) && !written[0].contains(".."),
            "{written:?}"
        );
        assert_eq!(names_in(&root), ["cache", "figure.pdf"]);
        assert_eq!(names_in(&cache), ["pdf_images"]);
    }

    /// D14, as on main: a link planted where the image folder goes is
    /// followed, and the image is saved where it points.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_image_folder_is_followed_as_main_does() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"Im0", &pdf);
        let cache = root.join("cache");
        let outside = root.join("outside");
        fs::create_dir(&cache).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("pdf_images")).unwrap();

        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await;

        assert_saved(result);
        assert_eq!(names_in(&outside).len(), 1);
    }

    /// D14, as on main: a link planted as the cache folder itself is
    /// followed too, and the image folder is created where it points.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_cache_folder_is_followed_as_main_does() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"Im0", &pdf);
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        let cache = root.join("cache");
        std::os::unix::fs::symlink(&outside, &cache).unwrap();

        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await;

        assert_saved(result);
        assert_eq!(names_in(&outside.join("pdf_images")).len(), 1);
    }

    /// The answer an extraction that saved its image gives.
    fn assert_saved(result: Result<Vec<Content>, ErrorData>) {
        let content = result.unwrap_or_else(|error| panic!("{}", error.message));
        let text = &content[0].as_text().unwrap().text;
        assert!(text.contains("Saved image to:"), "{text}");
    }

    /// Make `link` a directory junction to `target`, which needs no
    /// administrator rights, unlike a symbolic link.
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// D14 on Windows, as on main: a junction planted at the image folder,
    /// or as the cache folder itself, is followed the way a link is on Unix,
    /// and the image is saved where it points.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_at_the_image_folder_or_the_cache_is_followed_as_main_does() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"Im0", &pdf);
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();

        let cache = root.join("cache");
        fs::create_dir(&cache).unwrap();
        junction(&cache.join("pdf_images"), &outside);
        assert_saved(pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await);
        assert_eq!(names_in(&outside).len(), 1);

        let elsewhere = root.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let linked_cache = root.join("linked-cache");
        junction(&linked_cache, &elsewhere);
        assert_saved(pdf_tool(pdf.to_str().unwrap(), "extract_images", &linked_cache).await);
        assert_eq!(names_in(&elsewhere.join("pdf_images")).len(), 1);
    }

    /// What a page draws, and the images and drawings it names.
    type Page<'a> = (&'a [&'a str], &'a [(&'a str, Stream)]);

    /// A PDF of invented pages: each has its drawing instructions, in as many streams as given,
    /// and its images by name. Resources sit on the page, or on the parent it inherits from.
    fn pdf(pages: &[Page<'_>], inherited: bool) -> Vec<u8> {
        use lopdf::dictionary;
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut kids = Vec::new();
        let mut shared = None;
        for (contents, images) in pages {
            let mut xobjects = Dictionary::new();
            for (name, stream) in *images {
                xobjects.set(*name, doc.add_object(stream.clone()));
            }
            let resources = doc.add_object(dictionary! { "XObject" => xobjects });
            let streams: Vec<Object> = contents
                .iter()
                .map(|text| {
                    doc.add_object(Stream::new(Dictionary::new(), text.as_bytes().to_vec()))
                        .into()
                })
                .collect();
            let mut page = dictionary! { "Type" => "Page", "Parent" => pages_id };
            match streams.len() {
                0 => {}
                1 => page.set("Contents", streams[0].clone()),
                _ => page.set("Contents", streams),
            }
            if inherited {
                shared = Some(resources);
            } else {
                page.set("Resources", resources);
            }
            kids.push(Object::Reference(doc.add_object(page)));
        }
        let mut parent = dictionary! {
            "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids,
        };
        if let Some(resources) = shared {
            parent.set("Resources", resources);
        }
        doc.objects.insert(pages_id, Object::Dictionary(parent));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn picture(width: i64, height: i64, bits: i64, space: Object, filter: &str) -> Dictionary {
        use lopdf::dictionary;
        let mut dict = dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => width, "Height" => height,
            "BitsPerComponent" => bits, "ColorSpace" => space,
        };
        if !filter.is_empty() {
            dict.set("Filter", filter);
        }
        dict
    }

    /// A scanned page as a scanner writes it: one JPEG.
    fn scan() -> Stream {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(40, 30)
            .write_to(&mut jpeg, image::ImageOutputFormat::Jpeg(80))
            .unwrap();
        Stream::new(
            picture(40, 30, 8, "DeviceRGB".into(), "DCTDecode"),
            jpeg.into_inner(),
        )
    }

    fn flate(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn text_in(bytes: &[u8]) -> String {
        extract_text_from_bytes(bytes).unwrap()[0]
            .as_text()
            .unwrap()
            .text
            .clone()
    }

    async fn images_in(bytes: &[u8]) -> (String, Vec<(String, image::DynamicImage)>) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("invented.pdf");
        fs::write(&path, bytes).unwrap();
        let answer = pdf_tool(path.to_str().unwrap(), "extract_images", folder.path())
            .await
            .unwrap()[0]
            .as_text()
            .unwrap()
            .text
            .clone();
        let saved = folder.path().join("pdf_images");
        let opened = names_in(&saved)
            .into_iter()
            .map(|name| {
                // The format is read from the bytes, so a wrong extension shows.
                let file = saved.join(&name);
                let format = image::guess_format(&fs::read(&file).unwrap()).unwrap();
                assert_eq!(image::ImageFormat::from_path(&file).unwrap(), format);
                (name, image::open(&file).unwrap())
            })
            .collect();
        (answer, opened)
    }

    /// The report behind this: a scanned form came back as blank pages, and asking for its images
    /// answered that there were none.
    #[tokio::test]
    async fn a_scan_says_it_was_not_read_and_its_page_can_be_looked_at() {
        let bytes = pdf(&[(&["q /Im0 Do Q"], &[("Im0", scan())])], false);
        let text = text_in(&bytes);
        assert!(text.starts_with("No text found in PDF"), "{text}");
        assert!(text.contains("No text layer on page 1:"), "{text}");
        assert!(text.contains("run extract_images"), "{text}");
        assert!(text.contains("Do not guess what it says"), "{text}");
        assert!(
            text.contains("Page 1:\n[no text layer; this page is an image]"),
            "{text}"
        );

        let (answer, images) = images_in(&bytes).await;
        assert!(answer.starts_with("Found 1 images:"), "{answer}");
        assert!(images[0].0.ends_with(".jpg"), "{}", images[0].0);
        assert_eq!((images[0].1.width(), images[0].1.height()), (40, 30));
    }

    #[test]
    fn a_mixed_pdf_gives_its_text_and_names_the_pages_that_were_not_read() {
        let bytes = pdf(
            &[
                (&["BT (Quality) Tj (7.5) Tj ET"], &[]),
                (&["/Im0 Do"], &[("Im0", scan())]),
                (&["/Im0 Do"], &[("Im0", scan())]),
                (&["BT (Left eye) Tj ET"], &[("Logo", scan())]),
                (&[""], &[]),
                (&["/Im0 Do"], &[("Im0", scan())]),
            ],
            false,
        );
        let text = text_in(&bytes);
        assert!(text.starts_with("Extracted text from PDF:"), "{text}");
        assert!(text.contains("No text layer on page 2-3, 6:"), "{text}");
        assert!(text.contains("Page 1:\nQuality 7.5"), "{text}");
        assert!(text.contains("Page 4:\nLeft eye"), "{text}");
        assert!(text.contains("Page 5:\n[no text on this page]"), "{text}");

        let plain = text_in(&pdf(&[(&["BT (287) Tj ET"], &[])], false));
        assert!(!plain.contains("Do not guess"), "{plain}");
    }

    /// A page may keep its instructions in several streams. Only the first form was read, so such
    /// a page came back empty.
    #[test]
    fn a_page_in_several_streams_is_read_in_order() {
        let text = text_in(&pdf(
            &[(&["BT (Central thickness) Tj", "(287) Tj ET"], &[])],
            false,
        ));
        assert!(text.contains("Central thickness 287"), "{text}");
    }

    #[test]
    fn text_in_a_reused_drawing_is_read_and_text_in_another_numbering_is_not_guessed() {
        use lopdf::dictionary;
        let form = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form" },
            b"BT (Signal strength 9) Tj ET".to_vec(),
        );
        let text = text_in(&pdf(&[(&["/Fm0 Do"], &[("Fm0", form)])], false));
        assert!(text.contains("Signal strength 9"), "{text}");

        // Two bytes a letter, as an embedded font can number them.
        let text = text_in(&pdf(&[(&["BT <00240025> Tj ET"], &[])], false));
        assert!(
            text.contains("[the text on this page could not be read]"),
            "{text}"
        );
        assert!(text.contains("Text on page 1 is stored in a way"), "{text}");
        assert!(!text.contains('$'), "{text}");
    }

    #[test]
    fn a_drawing_that_uses_itself_ends() {
        use lopdf::dictionary;
        let form = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form" },
            [b"BT (9) Tj ET ".to_vec(), b"/Fm0 Do ".repeat(50)].concat(),
        );
        let text = text_in(&pdf(&[(&["/Fm0 Do"], &[("Fm0", form)])], false));
        assert!(text.contains("could not be read]"), "{text}");
        assert!(text.len() < 100_000, "{}", text.len());
    }

    #[tokio::test]
    async fn bare_pixels_are_saved_as_a_real_png() {
        use lopdf::dictionary;
        let rgb = Stream::new(
            picture(2, 1, 8, "DeviceRGB".into(), "FlateDecode"),
            flate(&[250, 0, 0, 0, 0, 250]),
        );
        // One bit a pixel, with a PNG predictor and its settings in a list, as scanners write.
        let mut line = picture(10, 2, 1, "DeviceGray".into(), "");
        line.set("Filter", vec![Object::Name(b"FlateDecode".to_vec())]);
        line.set(
            "DecodeParms",
            vec![Object::Dictionary(dictionary! {
                "Predictor" => 15, "Columns" => 10, "BitsPerComponent" => 1, "Colors" => 1,
            })],
        );
        let line = Stream::new(line, flate(&[0, 0b1010_0000, 0b0100_0000, 2, 0, 0]));
        let palette = Object::Array(vec![
            "Indexed".into(),
            "DeviceRGB".into(),
            1.into(),
            Object::string_literal(vec![1, 2, 3, 200, 201, 202]),
        ]);
        let indexed = Stream::new(picture(2, 1, 4, palette, ""), vec![0x10]);
        let ink = Stream::new(
            picture(1, 1, 8, "DeviceCMYK".into(), ""),
            vec![0, 255, 255, 0],
        );
        let mut mask = picture(8, 1, 1, "DeviceGray".into(), "");
        mask.remove(b"ColorSpace");
        mask.remove(b"BitsPerComponent");
        mask.set("ImageMask", true);
        mask.set("Decode", vec![1.into(), 0.into()]);
        let mask = Stream::new(mask, vec![0b1000_0000]);

        let bytes = pdf(
            &[(
                &[],
                &[
                    ("A_rgb", rgb),
                    ("B_line", line),
                    ("C_indexed", indexed),
                    ("D_ink", ink),
                    ("E_mask", mask),
                ],
            )],
            true,
        );
        let (answer, images) = images_in(&bytes).await;
        assert!(answer.starts_with("Found 5 images:"), "{answer}");
        let of = |name: &str| {
            let found = images.iter().find(|(file, _)| file.contains(name));
            found
                .unwrap_or_else(|| panic!("{name}: {answer}"))
                .1
                .to_rgb8()
        };
        assert_eq!(of("A_rgb").into_raw(), [250, 0, 0, 0, 0, 250]);
        let line = of("B_line");
        assert_eq!(line.dimensions(), (10, 2));
        for row in 0..2 {
            let white: Vec<u32> = (0..10).filter(|&x| line[(x, row)].0[0] == 255).collect();
            assert_eq!(white, [0, 2, 9], "row {row}");
        }
        assert_eq!(of("C_indexed").into_raw(), [200, 201, 202, 1, 2, 3]);
        assert_eq!(of("D_ink").into_raw(), [255, 0, 0]);
        assert_eq!(of("E_mask")[(0, 0)].0, [0, 0, 0]);
        assert_eq!(of("E_mask")[(1, 0)].0, [255, 255, 255]);
        assert!(images.iter().all(|(name, _)| name.ends_with(".png")));
    }

    /// What cannot be written as a picture is named with its page. It used to be left out, or
    /// written as bytes no program opens.
    #[tokio::test]
    async fn an_image_that_cannot_be_saved_is_named() {
        let fax = Stream::new(
            picture(8, 8, 1, "DeviceGray".into(), "CCITTFaxDecode"),
            vec![1, 2, 3],
        );
        let short = Stream::new(picture(100, 100, 8, "DeviceRGB".into(), ""), vec![0; 10]);
        let huge = Stream::new(
            picture(i64::MAX, i64::MAX, 8, "DeviceGray".into(), ""),
            vec![0; 10],
        );
        let bytes = pdf(
            &[
                (&[], &[("Im0", fax.clone())]),
                (&[], &[("Im0", short)]),
                (&[], &[("Im0", huge)]),
                (&[], &[("Im0", scan())]),
            ],
            false,
        );
        let (answer, images) = images_in(&bytes).await;
        assert_eq!(images.len(), 1, "{answer}");
        for line in [
            "page 1: a fax encoded scan (CCITT)",
            "page 2: an image whose data is cut short",
            "page 3: an image of",
            "Tell the person which pages these are.",
        ] {
            assert!(answer.contains(line), "{line}: {answer}");
        }
        let (answer, _) = images_in(&pdf(&[(&[], &[("Im0", fax)])], false)).await;
        assert!(
            answer.starts_with("No image in this PDF could be saved"),
            "{answer}"
        );
    }

    #[tokio::test]
    async fn test_pdf_invalid_path() {
        let cache_dir = tempfile::tempdir().unwrap().keep();
        let result = pdf_tool("nonexistent.pdf", "extract_text", &cache_dir).await;

        assert!(result.is_err(), "Should fail with invalid path");
    }

    #[tokio::test]
    async fn test_pdf_invalid_operation() {
        let test_pdf_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/webdocuments/tests/data/test.pdf");
        let cache_dir = tempfile::tempdir().unwrap().keep();

        let result = pdf_tool(
            test_pdf_path.to_str().unwrap(),
            "invalid_operation",
            &cache_dir,
        )
        .await;

        assert!(result.is_err(), "Should fail with invalid operation");
    }
}
