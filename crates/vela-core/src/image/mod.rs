//! Project-local raster resources are verified on read and again when
//! crossing the SVG boundary (the bytes might come from a JS module).
mod formats;
use crate::{Error, Result, Value, Vm};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::rc::Rc;

impl Vm {
    pub(crate) fn read_image(&mut self, args: Vec<Value>, at: usize) -> Result<Value> {
        let [arg] = args.as_slice() else {
            return Err(Error::new(at, "E_TYPE", "read() expects one image path"));
        };
        if let Value::Units(_) = arg {
            return Err(Error::new(
                at,
                "E_IMAGE_PATH",
                "Invalid Unicode in image path",
            ));
        }
        let Value::Str(path) = arg else {
            return Err(Error::new(
                at,
                "E_TYPE",
                "read() expects an image path string",
            ));
        };
        if self.options.module_root.is_none() {
            return Err(Error::new(
                at,
                "E_IMAGE_DISABLED",
                "Image reads require file imports and a project directory",
            ));
        }
        self.charge(at, 1 + path.chars().count() / 64, 4 * path.chars().count())?;
        let (key,file)=self.resolve_file(self.file,path,at).map_err(|e|{
            let msg=if e.code=="E_IMPORT_NOT_FOUND"{format!("Expected a regular image file at '{path}'")}else{format!("Expected a relative image path inside the project, distinct from output files ('{path}')")};
            Error::new(at,"E_IMAGE_PATH",msg)
        })?;
        let io_error = |_| Error::new(at, "E_IMAGE_PATH", format!("Cannot read image '{path}'"));
        let size = usize::try_from(file.metadata().map_err(io_error)?.len()).unwrap_or(usize::MAX);
        if size > self.limits.export_bytes {
            return Err(self.exceeded(at, "export_bytes", size));
        }
        self.charge(at, 1 + size / 64, size.saturating_add(256))?;
        let mut data = Vec::new();
        std::fs::File::open(file)
            .map_err(io_error)?
            .take((size as u64).saturating_add(1))
            .read_to_end(&mut data)
            .map_err(io_error)?;
        if data.len() != size {
            return Err(Error::new(
                at,
                "E_IMAGE_PATH",
                format!("Image changed while reading '{path}'"),
            ));
        }
        let (kind, w, h) = formats::identify(&data, at)?;
        let info = json!({"path":key,"sha256":format!("{:x}",Sha256::digest(&data)),"size":size,"format":kind,"width":w,"height":h});
        if let Some(prev) = self.image_resources.iter().find(|prev| prev["path"] == key) {
            if *prev != info {
                return Err(Error::new(
                    at,
                    "E_IMAGE_PATH",
                    format!("Image changed during compilation ('{path}')"),
                ));
            }
        } else {
            self.image_resources.push(info);
        }
        Ok(Value::Bytes(Rc::new(data)))
    }

    pub(crate) fn data_uri(&mut self, data: &[u8], at: usize) -> Result<String> {
        if data.len() > self.limits.export_bytes {
            return Err(self.exceeded(at, "export_bytes", data.len()));
        }
        self.charge(at, 1 + data.len() / 64, 0)?;
        let (kind, _, _) = formats::identify(data, at)?;
        let mut uri = format!("data:image/{kind};base64,");
        let size = uri.len() + 4 * data.len().div_ceil(3);
        if size > self.limits.output {
            return Err(self.exceeded(at, "output", size));
        }
        self.charge(at, 1 + size / 64, size * 4)?;
        uri.reserve_exact(size - uri.len());
        STANDARD.encode_string(data, &mut uri);
        Ok(uri)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_payload_checked_independently_of_file_io() {
        let mut vm = Vm::new(Default::default());
        let png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let bytes = STANDARD.decode(png).unwrap();
        assert_eq!(
            vm.data_uri(&bytes, 6).unwrap(),
            format!("data:image/png;base64,{png}")
        );
        let invalid = vm.data_uri(b"not-an-image", 6).unwrap_err();
        assert_eq!(invalid.code, "E_IMAGE_FORMAT");
        assert_eq!(invalid.at, 6);
        vm.limits.output = bytes.len();
        assert_eq!(
            vm.data_uri(&bytes, 0).unwrap_err().details["budget"]["metric"],
            "output"
        );
        vm.limits.export_bytes = bytes.len() - 1;
        assert_eq!(
            vm.data_uri(&bytes, 0).unwrap_err().details["budget"]["metric"],
            "export_bytes"
        );
    }
}
