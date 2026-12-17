//! Bounded-size and bounded-time pure-Rust PDF text extraction (#211).
//!
//! Uses `lopdf` inside `tokio::task::spawn_blocking` with `catch_unwind`,
//! strict input-byte, page-count, output-byte and wall-clock timeout caps so
//! hostile or huge PDFs cannot hang or exhaust memory in the worker or API.

use std::time::{Duration, Instant};

/// Resource limits for PDF text extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfLimits {
    /// Maximum input PDF size in bytes.
    pub max_bytes: usize,
    /// Maximum number of pages extracted from one PDF.
    pub max_pages: usize,
    /// Maximum extracted UTF-8 text size in bytes.
    pub max_output_bytes: usize,
    /// Wall-clock timeout for parsing and extracting one PDF.
    pub timeout: Duration,
}

impl Default for PdfLimits {
    fn default() -> Self {
        Self {
            max_bytes: 10 * 1024 * 1024,       // 10 MiB
            max_pages: 200,                    // 200 pages
            max_output_bytes: 4 * 1024 * 1024, // 4 MiB extracted text
            timeout: Duration::from_secs(5),   // 5 seconds
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PdfError {
    #[error("PDF exceeds size limit of {max} bytes")]
    TooLarge { max: usize },
    #[error("PDF has {pages} pages, exceeding the limit of {max}")]
    TooManyPages { pages: usize, max: usize },
    #[error("extracted PDF text exceeds limit of {max} bytes")]
    OutputTooLarge { max: usize },
    #[error("PDF text extraction timed out after {timeout_ms} ms")]
    Timeout { timeout_ms: u64 },
    #[error("response is not a valid PDF document")]
    NotPdf,
    #[error("encrypted PDFs are not supported")]
    Encrypted,
    #[error("could not parse PDF: {0}")]
    Parse(String),
}

/// Quick magic-header check: PDF files start with `%PDF-` (allowing up to 1 KiB
/// of leading whitespace or junk as per PDF 1.7 §7.5.2).
pub fn looks_like_pdf(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(5).any(|w| w == b"%PDF-")
}

/// Extract plain text from a PDF asynchronously on the blocking pool with
/// strict size, page and wall-clock time limits.
pub async fn extract_text_async(bytes: Vec<u8>, limits: PdfLimits) -> Result<String, PdfError> {
    if bytes.len() > limits.max_bytes {
        return Err(PdfError::TooLarge {
            max: limits.max_bytes,
        });
    }
    if !looks_like_pdf(&bytes) {
        return Err(PdfError::NotPdf);
    }
    let timeout = limits.timeout;
    let task = tokio::task::spawn_blocking(move || extract_text_sync(&bytes, limits));
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(join_err)) => Err(PdfError::Parse(format!("worker failed: {join_err}"))),
        Err(_) => Err(PdfError::Timeout {
            timeout_ms: timeout.as_millis() as u64,
        }),
    }
}

/// Synchronous bounded PDF text extraction (runs inside `spawn_blocking` and
/// `catch_unwind` so malformed PDFs can never panic the caller).
pub fn extract_text_sync(bytes: &[u8], limits: PdfLimits) -> Result<String, PdfError> {
    if bytes.len() > limits.max_bytes {
        return Err(PdfError::TooLarge {
            max: limits.max_bytes,
        });
    }
    if !looks_like_pdf(bytes) {
        return Err(PdfError::NotPdf);
    }
    let deadline = Instant::now() + limits.timeout;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        extract_inner(bytes, limits, deadline)
    }));
    match outcome {
        Ok(res) => res,
        Err(_) => Err(PdfError::Parse(
            "PDF parser panicked on malformed input".into(),
        )),
    }
}

fn extract_inner(bytes: &[u8], limits: PdfLimits, deadline: Instant) -> Result<String, PdfError> {
    let doc = lopdf::Document::load_mem(bytes).map_err(|e| PdfError::Parse(e.to_string()))?;
    if Instant::now() > deadline {
        return Err(PdfError::Timeout {
            timeout_ms: limits.timeout.as_millis() as u64,
        });
    }
    if doc.is_encrypted() {
        return Err(PdfError::Encrypted);
    }
    let pages = doc.get_pages();
    if pages.len() > limits.max_pages {
        return Err(PdfError::TooManyPages {
            pages: pages.len(),
            max: limits.max_pages,
        });
    }

    let mut out = String::new();
    for &page_num in pages.keys() {
        if Instant::now() > deadline {
            return Err(PdfError::Timeout {
                timeout_ms: limits.timeout.as_millis() as u64,
            });
        }
        let page_text = doc
            .extract_text(&[page_num])
            .map_err(|e| PdfError::Parse(format!("page {page_num}: {e}")))?;
        if !out.is_empty() && !page_text.is_empty() {
            out.push('\n');
        }
        if out.len().saturating_add(page_text.len()) > limits.max_output_bytes {
            return Err(PdfError::OutputTooLarge {
                max: limits.max_output_bytes,
            });
        }
        out.push_str(&page_text);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use lopdf::content::{Content, Operation};
    use lopdf::{Document, Object, Stream, dictionary};

    use super::*;

    /// Build a minimal valid PDF fixture in memory with one page per entry in `pages`.
    pub(crate) fn fixture_pdf(pages: &[&str]) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! {
                "F1" => font_id,
            },
        });

        let mut kids = Vec::with_capacity(pages.len());
        for text in pages {
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 12.into()]),
                    Operation::new("Td", vec![50.into(), 700.into()]),
                    Operation::new("Tj", vec![Object::string_literal(*text)]),
                    Operation::new("ET", vec![]),
                ],
            };
            let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "Contents" => content_id,
                "Resources" => resources_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            });
            kids.push(page_id.into());
        }

        let pages_dict = dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages.len() as i64,
        };
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);

        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        buf
    }

    #[tokio::test]
    async fn extracts_text_from_multi_page_fixture_pdf() {
        let pdf = fixture_pdf(&["Quarterly Report 2026", "Revenue grew 15 percent"]);
        let text = extract_text_async(pdf, PdfLimits::default()).await.unwrap();
        assert!(text.contains("Quarterly Report 2026"), "{text:?}");
        assert!(text.contains("Revenue grew 15 percent"), "{text:?}");
    }

    #[tokio::test]
    async fn enforces_size_page_output_and_timeout_limits() {
        let pdf = fixture_pdf(&["Page One", "Page Two", "Page Three"]);

        // Input byte cap
        let err = extract_text_async(
            pdf.clone(),
            PdfLimits {
                max_bytes: 32,
                ..PdfLimits::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, PdfError::TooLarge { max: 32 });

        // Page count cap
        let err = extract_text_async(
            pdf.clone(),
            PdfLimits {
                max_pages: 2,
                ..PdfLimits::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, PdfError::TooManyPages { pages: 3, max: 2 });

        // Output byte cap
        let err = extract_text_async(
            pdf.clone(),
            PdfLimits {
                max_output_bytes: 5,
                ..PdfLimits::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, PdfError::OutputTooLarge { max: 5 });

        // Timeout cap (0 ms)
        let err = extract_text_async(
            pdf,
            PdfLimits {
                timeout: Duration::ZERO,
                ..PdfLimits::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, PdfError::Timeout { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn rejects_non_pdf_and_corrupted_pdf_cleanly() {
        assert_eq!(
            extract_text_async(b"<html>not a pdf</html>".to_vec(), PdfLimits::default()).await,
            Err(PdfError::NotPdf)
        );
        let corrupt = b"%PDF-1.7\ncorrupt garbage without xref".to_vec();
        assert!(matches!(
            extract_text_async(corrupt, PdfLimits::default()).await,
            Err(PdfError::Parse(_))
        ));
    }
}
