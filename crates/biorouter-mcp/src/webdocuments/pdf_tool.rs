use biorouter_sandbox::{AccessMode, BoundedFs};
use lopdf::{content::Content as PdfContent, Document, Object};
use rmcp::model::{Content, ErrorCode, ErrorData};
use std::{fs, path::Path};

/// The folder inside the cache that extracted images are saved to.
const PDF_IMAGE_DIRECTORY: &str = "pdf_images";

/// The longest part of an image file name a document may choose.
const MAX_IMAGE_LABEL_CHARS: usize = 64;

/// The image folder, held as a bounded directory anchored at the cache.
///
/// J-P02: the cache folder is opened without following a link at its own
/// name, and the image folder is created and opened inside it the same way,
/// so a link planted at either one is refused rather than followed, and every
/// image is written through the folder's handle.
fn image_cache(cache_dir: &Path) -> Result<BoundedFs, ErrorData> {
    let failed = |e: std::io::Error| {
        ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            format!("Failed to create image cache directory: {}", e),
            None,
        )
    };
    fs::create_dir_all(cache_dir).map_err(failed)?;
    BoundedFs::open_anchored(cache_dir)
        .and_then(|cache| cache.create_private_subdirectory(PDF_IMAGE_DIRECTORY))
        .map_err(failed)
}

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

#[allow(clippy::too_many_lines)]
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

        "extract_images" => {
            let images_dir = image_cache(cache_dir)?;

            let mut images = Vec::new();
            let mut image_count = 0;

            // Helper function to determine file extension based on stream dict
            fn get_image_extension(dict: &lopdf::Dictionary) -> &'static str {
                if let Ok(filter) = dict.get(b"Filter") {
                    match filter {
                        Object::Name(name) => {
                            match name.as_slice() {
                                b"DCTDecode" => ".jpg",
                                b"JBIG2Decode" => ".jbig2",
                                b"JPXDecode" => ".jp2",
                                b"CCITTFaxDecode" => ".tiff",
                                b"FlateDecode" => {
                                    // PNG-like images often use FlateDecode
                                    // Check color space to confirm
                                    if let Ok(cs) = dict.get(b"ColorSpace") {
                                        if let Ok(name) = cs.as_name() {
                                            if name == b"DeviceRGB" || name == b"DeviceGray" {
                                                return ".png";
                                            }
                                        }
                                    }
                                    ".raw"
                                }
                                _ => ".raw",
                            }
                        }
                        Object::Array(filters) => {
                            // If multiple filters, check the last one
                            if let Some(Object::Name(name)) = filters.last() {
                                match name.as_slice() {
                                    b"DCTDecode" => return ".jpg",
                                    b"JPXDecode" => return ".jp2",
                                    _ => {}
                                }
                            }
                            ".raw"
                        }
                        _ => ".raw",
                    }
                } else {
                    ".raw"
                }
            }

            // Process each page
            for (page_num, page_id) in doc.get_pages() {
                let page = doc.get_object(page_id).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get page {}: {}", page_num, e),
                        None,
                    )
                })?;

                let page_dict = page.as_dict().map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get page dict {}: {}", page_num, e),
                        None,
                    )
                })?;

                // Get page resources - handle both direct dict and reference
                let resources = match page_dict.get(b"Resources") {
                    Ok(res) => match res {
                        Object::Dictionary(dict) => Ok(dict),
                        Object::Reference(id) => doc
                            .get_object(*id)
                            .map_err(|e| {
                                ErrorData::new(
                                    ErrorCode::RESOURCE_NOT_FOUND,
                                    format!("Failed to get resource reference: {}", e),
                                    None,
                                )
                            })
                            .and_then(|obj| {
                                obj.as_dict().map_err(|e| {
                                    ErrorData::new(
                                        ErrorCode::RESOURCE_NOT_FOUND,
                                        format!("Resource reference is not a dictionary: {}", e),
                                        None,
                                    )
                                })
                            }),
                        _ => Err(ErrorData::new(
                            ErrorCode::INTERNAL_ERROR,
                            "Resources is neither dictionary nor reference".to_string(),
                            None,
                        )),
                    },
                    Err(e) => Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get Resources: {}", e),
                        None,
                    )),
                }?;

                // Look for XObject dictionary - handle both direct dict and reference
                let xobjects = match resources.get(b"XObject") {
                    Ok(xobj) => match xobj {
                        Object::Dictionary(dict) => Ok(dict),
                        Object::Reference(id) => doc
                            .get_object(*id)
                            .map_err(|e| {
                                ErrorData::new(
                                    ErrorCode::INTERNAL_ERROR,
                                    format!("Failed to get XObject reference: {}", e),
                                    None,
                                )
                            })
                            .and_then(|obj| {
                                obj.as_dict().map_err(|e| {
                                    ErrorData::new(
                                        ErrorCode::INTERNAL_ERROR,
                                        format!("XObject reference is not a dictionary: {}", e),
                                        None,
                                    )
                                })
                            }),
                        _ => Err(ErrorData::new(
                            ErrorCode::INTERNAL_ERROR,
                            "XObject is neither dictionary nor reference".to_string(),
                            None,
                        )),
                    },
                    Err(e) => Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get XObject: {}", e),
                        None,
                    )),
                };

                if let Ok(xobjects) = xobjects {
                    for (name, xobject) in xobjects.iter() {
                        let xobject_id = xobject.as_reference().map_err(|_| {
                            ErrorData::new(
                                ErrorCode::INTERNAL_ERROR,
                                "Failed to get XObject reference".to_string(),
                                None,
                            )
                        })?;

                        let xobject = doc.get_object(xobject_id).map_err(|e| {
                            ErrorData::new(
                                ErrorCode::INTERNAL_ERROR,
                                format!("Failed to get XObject: {}", e),
                                None,
                            )
                        })?;

                        if let Ok(stream) = xobject.as_stream() {
                            // Check if it's an image
                            if let Ok(subtype) =
                                stream.dict.get(b"Subtype").and_then(|s| s.as_name())
                            {
                                if subtype == b"Image" {
                                    let extension = get_image_extension(&stream.dict);

                                    // Get image metadata
                                    let width = stream
                                        .dict
                                        .get(b"Width")
                                        .and_then(|w| w.as_i64())
                                        .unwrap_or(0);
                                    let height = stream
                                        .dict
                                        .get(b"Height")
                                        .and_then(|h| h.as_i64())
                                        .unwrap_or(0);
                                    let bpc = stream
                                        .dict
                                        .get(b"BitsPerComponent")
                                        .and_then(|b| b.as_i64())
                                        .unwrap_or(0);

                                    // Get the image data
                                    if let Ok(data) = stream.get_plain_content() {
                                        let file_name = image_file_name(
                                            page_num,
                                            xobject_id.0,
                                            name,
                                            extension,
                                        );
                                        let image = images_dir
                                            .bind(&file_name, AccessMode::Write)
                                            .and_then(|image| {
                                                image.atomic_write(&data).map(|()| image)
                                            })
                                            .map_err(|e| {
                                                ErrorData::new(
                                                    ErrorCode::INTERNAL_ERROR,
                                                    format!("Failed to write image: {}", e),
                                                    None,
                                                )
                                            })?;
                                        let image_path = image.absolute_path();

                                        images.push(format!(
                                            "Saved image to: {} ({}x{}, {} bits per component)",
                                            image_path.display(),
                                            width,
                                            height,
                                            bpc
                                        ));
                                        image_count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if images.is_empty() {
                "No images found in PDF".to_string()
            } else {
                format!("Found {} images:\n{}", image_count, images.join("\n"))
            }
        }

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

fn page_content(doc: &Document, page_id: lopdf::ObjectId) -> Option<PdfContent> {
    let page = doc.get_object(page_id).ok()?.as_dict().ok()?;
    let contents = page.get(b"Contents").ok()?.as_reference().ok()?;
    let stream = doc.get_object(contents).ok()?.as_stream().ok()?;
    PdfContent::decode(&stream.get_plain_content().ok()?).ok()
}

fn extract_text(doc: &Document) -> String {
    let mut text = String::new();

    // Iterate over each page in the document
    for (page_num, page_id) in doc.get_pages() {
        text.push_str(&format!("Page {}:\n", page_num));

        if let Some(content) = page_content(doc, page_id) {
            for operation in content.operations {
                match operation.operator.as_ref() {
                    // "Tj" operator: show text
                    "Tj" => {
                        for operand in operation.operands {
                            if let Object::String(ref bytes, _) = operand {
                                if let Ok(s) = std::str::from_utf8(bytes) {
                                    text.push_str(s);
                                }
                            }
                        }
                        text.push(' ');
                    }
                    // "TJ" operator: show text with positioning
                    "TJ" => {
                        if let Some(Object::Array(ref arr)) = operation.operands.first() {
                            let mut last_was_text = false;
                            for element in arr {
                                match element {
                                    Object::String(ref bytes, _) => {
                                        if let Ok(s) = std::str::from_utf8(bytes) {
                                            if last_was_text {
                                                text.push(' ');
                                            }
                                            text.push_str(s);
                                            last_was_text = true;
                                        }
                                    }
                                    Object::Integer(offset) => {
                                        // Large negative offsets often indicate word spacing
                                        if *offset < -100 {
                                            text.push(' ');
                                            last_was_text = false;
                                        }
                                    }
                                    Object::Real(offset) => {
                                        if *offset < -100.0 {
                                            text.push(' ');
                                            last_was_text = false;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            text.push(' ');
                        }
                    }
                    _ => (), // Ignore other operators
                }
            }
        }
        text.push('\n');
    }

    if text.trim().is_empty() {
        "No text found in PDF".to_string()
    } else {
        format!("Extracted text from PDF:\n\n{}", text)
    }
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

    /// Write a one-page PDF whose single image is named `name` in the page's
    /// resources. The name is the document's own choice.
    fn pdf_with_an_image_named(name: &[u8], path: &Path) {
        use lopdf::{dictionary, Dictionary, Stream};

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

    /// A link planted where the image folder goes is refused, not followed:
    /// nothing is written where it points.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_image_folder_is_refused() {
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

        assert_cache_refused(result);
        assert!(names_in(&outside).is_empty());
    }

    /// A link planted as the cache folder itself is refused too, so the image
    /// folder is never created where it points.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_cache_folder_is_refused() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"Im0", &pdf);
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        let cache = root.join("cache");
        std::os::unix::fs::symlink(&outside, &cache).unwrap();

        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await;

        assert_cache_refused(result);
        assert!(names_in(&outside).is_empty());
    }

    /// The refusal a link or junction at the cache or the image folder gets:
    /// the cache cannot be made, so nothing is extracted.
    fn assert_cache_refused(result: Result<Vec<Content>, ErrorData>) {
        let error = result.expect_err("extraction followed a link out of the cache");
        assert!(
            error
                .message
                .starts_with("Failed to create image cache directory"),
            "{}",
            error.message
        );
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

    /// Windows: a junction planted at the image folder, or as the cache
    /// folder itself, is refused the way a link is on Unix, and nothing is
    /// written where it points.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_at_the_image_folder_or_the_cache_is_refused() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let pdf = root.join("figure.pdf");
        pdf_with_an_image_named(b"Im0", &pdf);
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();

        let cache = root.join("cache");
        fs::create_dir(&cache).unwrap();
        junction(&cache.join(PDF_IMAGE_DIRECTORY), &outside);
        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &cache).await;
        assert_cache_refused(result);
        assert!(names_in(&outside).is_empty());

        let linked_cache = root.join("linked-cache");
        junction(&linked_cache, &outside);
        let result = pdf_tool(pdf.to_str().unwrap(), "extract_images", &linked_cache).await;
        assert_cache_refused(result);
        assert!(names_in(&outside).is_empty());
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
