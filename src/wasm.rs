use wasm_bindgen::prelude::*;
use crate::Document;
use std::collections::BTreeMap;

#[wasm_bindgen]
pub struct PdfDocument {
    inner: Document,
}

#[wasm_bindgen]
impl PdfDocument {
    /// Create a new empty PDF document
    #[wasm_bindgen(constructor)]
    pub fn new() -> PdfDocument {
        PdfDocument {
            inner: Document::new(),
        }
    }

    /// Load a PDF document from bytes
    #[wasm_bindgen]
    pub fn from_bytes(bytes: &[u8]) -> Result<PdfDocument, JsValue> {
        Document::load_mem(bytes)
            .map(|doc| PdfDocument { inner: doc })
            .map_err(|e| JsValue::from_str(&format!("Failed to load PDF: {}", e)))
    }

    /// Get the number of pages in the document
    #[wasm_bindgen]
    pub fn get_page_count(&self) -> u32 {
        self.inner.get_pages().len() as u32
    }

    /// Get the PDF version as a string
    #[wasm_bindgen]
    pub fn get_version(&self) -> String {
        self.inner.version.clone()
    }

    /// Save the document to bytes (traditional format)
    #[wasm_bindgen]
    pub fn to_bytes(&self) -> Result<Vec<u8>, JsValue> {
        let mut buffer = Vec::new();
        let mut doc = self.inner.clone();
        doc.save_to(&mut buffer)
            .map(|_| buffer)
            .map_err(|e| JsValue::from_str(&format!("Failed to save PDF: {}", e)))
    }

    /// Save the document to bytes with modern compression (object streams)
    #[wasm_bindgen]
    pub fn to_bytes_compressed(&self) -> Result<Vec<u8>, JsValue> {
        let mut buffer = Vec::new();
        let mut doc = self.inner.clone();

        // Use modern save with object streams for better compression
        use crate::SaveOptions;
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .compression_level(9)
            .build();

        doc.save_with_options(&mut buffer, options)
            .map(|_| buffer)
            .map_err(|e| JsValue::from_str(&format!("Failed to save compressed PDF: {}", e)))
    }

    /// Extract text from all pages
    #[wasm_bindgen]
    pub fn extract_all_text(&self) -> Result<String, JsValue> {
        let pages: Vec<u32> = self.inner.get_pages().keys().cloned().collect();
        self.inner.extract_text(&pages)
            .map_err(|e| JsValue::from_str(&format!("Failed to extract text: {}", e)))
    }

    /// Compress the document using object streams (in-place operation)
    #[wasm_bindgen]
    pub fn compress(&mut self) -> Result<(), JsValue> {
        self.inner.compress();
        Ok(())
    }

    /// Get document information as JSON string
    #[wasm_bindgen]
    pub fn get_info(&self) -> String {
        format!(
            r#"{{
  "version": "{}",
  "pages": {},
  "objects": {},
  "encrypted": {}
}}"#,
            self.inner.version,
            self.inner.get_pages().len(),
            self.inner.objects.len(),
            self.inner.encryption_state.is_some()
        )
    }
}

#[wasm_bindgen]
pub struct PdfOperations;

#[wasm_bindgen]
impl PdfOperations {
    /// Merge multiple PDF documents - accepts an array of Uint8Arrays
    #[wasm_bindgen]
    pub fn merge_documents(documents_array: &js_sys::Array) -> Result<Vec<u8>, JsValue> {
        use crate::{Bookmark, Object};

        if documents_array.length() == 0 {
            return Err(JsValue::from_str("No documents to merge"));
        }

        let mut documents = Vec::new();

        // Load all documents from the array
        for i in 0..documents_array.length() {
            let doc_bytes = documents_array.get(i as u32).dyn_into::<js_sys::Uint8Array>()
                .map_err(|_| JsValue::from_str("All array elements must be Uint8Arrays"))?;
            let bytes = doc_bytes.to_vec();
            let doc = Document::load_mem(&bytes)
                .map_err(|e| JsValue::from_str(&format!("Failed to load document at index {}: {}", i, e)))?;
            documents.push(doc);
        }

        // Merge documents (following the README example)
        let mut max_id = 1;
        let mut pagenum = 1;
        let mut documents_pages = BTreeMap::new();
        let mut documents_objects = BTreeMap::new();
        let mut document = Document::with_version("1.5");

        for mut doc in documents {
            let mut first = false;
            doc.renumber_objects_with(max_id);

            max_id = doc.max_id + 1;

            documents_pages.extend(
                doc.get_pages()
                    .into_iter()
                    .map(|(_, object_id)| {
                        if !first {
                            let bookmark = Bookmark::new(
                                format!("Page_{}", pagenum),
                                [0.0, 0.0, 1.0],
                                0,
                                object_id
                            );
                            document.add_bookmark(bookmark, None);
                            first = true;
                            pagenum += 1;
                        }

                        (
                            object_id,
                            doc.get_object(object_id).unwrap().to_owned(),
                        )
                    })
                    .collect::<BTreeMap<_, _>>(),
            );
            documents_objects.extend(doc.objects);
        }

        // Process objects (similar to README example)
        let mut catalog_object: Option<(crate::ObjectId, Object)> = None;
        let mut pages_object: Option<(crate::ObjectId, Object)> = None;

        for (object_id, object) in documents_objects.iter() {
            match object.type_name().unwrap_or(b"") {
                b"Catalog" => {
                    catalog_object = Some((
                        if let Some((id, _)) = catalog_object { id } else { *object_id },
                        object.clone(),
                    ));
                }
                b"Pages" => {
                    if let Ok(dictionary) = object.as_dict() {
                        let mut dictionary = dictionary.clone();
                        if let Some((_, ref object)) = pages_object {
                            if let Ok(old_dictionary) = object.as_dict() {
                                dictionary.extend(old_dictionary);
                            }
                        }
                        pages_object = Some((
                            if let Some((id, _)) = pages_object { id } else { *object_id },
                            Object::Dictionary(dictionary),
                        ));
                    }
                }
                b"Page" => {}     // Ignored, processed later
                b"Outlines" => {} // Ignored
                b"Outline" => {}  // Ignored
                _ => {
                    document.objects.insert(*object_id, object.clone());
                }
            }
        }

        // Ensure we have pages and catalog
        if pages_object.is_none() {
            return Err(JsValue::from_str("Pages root not found"));
        }
        if catalog_object.is_none() {
            return Err(JsValue::from_str("Catalog root not found"));
        }

        // Process pages
        for (object_id, object) in documents_pages.iter() {
            if let Ok(dictionary) = object.as_dict() {
                let mut dictionary = dictionary.clone();
                dictionary.set("Parent", pages_object.as_ref().unwrap().0);
                document.objects.insert(*object_id, Object::Dictionary(dictionary));
            }
        }

        // Build pages object
        let catalog_object = catalog_object.unwrap();
        let pages_object = pages_object.unwrap();

        if let Ok(dictionary) = pages_object.1.as_dict() {
            let mut dictionary = dictionary.clone();
            dictionary.set("Count", documents_pages.len() as u32);
            dictionary.set(
                "Kids",
                documents_pages
                    .into_iter()
                    .map(|(object_id, _)| Object::Reference(object_id))
                    .collect::<Vec<_>>(),
            );
            document.objects.insert(pages_object.0, Object::Dictionary(dictionary));
        }

        // Build catalog object
        if let Ok(dictionary) = catalog_object.1.as_dict() {
            let mut dictionary = dictionary.clone();
            dictionary.set("Pages", pages_object.0);
            dictionary.remove(b"Outlines");
            document.objects.insert(catalog_object.0, Object::Dictionary(dictionary));
        }

        document.trailer.set("Root", catalog_object.0);
        document.max_id = document.objects.len() as u32;
        document.renumber_objects();
        document.adjust_zero_pages();

        if let Some(n) = document.build_outline() {
            if let Ok(Object::Dictionary(dict)) = document.get_object_mut(catalog_object.0) {
                dict.set("Outlines", Object::Reference(n));
            }
        }

        document.compress();

        // Save to bytes
        let mut buffer = Vec::new();
        document.save_to(&mut buffer)
            .map(|_| buffer)
            .map_err(|e| JsValue::from_str(&format!("Failed to save merged PDF: {}", e)))
    }

    /// Compress a PDF document from bytes
    #[wasm_bindgen]
    pub fn compress_document(doc_bytes: &[u8]) -> Result<Vec<u8>, JsValue> {
        let mut doc = Document::load_mem(doc_bytes)
            .map_err(|e| JsValue::from_str(&format!("Failed to load document: {}", e)))?;

        doc.compress();

        let mut buffer = Vec::new();

        // Use modern save with object streams for maximum compression
        use crate::SaveOptions;
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .compression_level(9)
            .build();

        doc.save_with_options(&mut buffer, options)
            .map(|_| buffer)
            .map_err(|e| JsValue::from_str(&format!("Failed to save compressed PDF: {}", e)))
    }

    /// Optimize a PDF document (maximum compression)
    #[wasm_bindgen]
    pub fn optimize_document(doc_bytes: &[u8]) -> Result<Vec<u8>, JsValue> {
        Self::compress_document(doc_bytes) // Reuse compress for now
    }
}