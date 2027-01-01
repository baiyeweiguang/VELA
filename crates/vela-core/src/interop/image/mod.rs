//! Project-local raster resources are verified on read and again when
//! crossing the SVG boundary.
use crate::{Execution, Result, Value};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;

pub(crate) fn identify(data: &[u8], at: usize) -> Result<(&'static str, u32, u32)> {
    vela_stdlib::image::identify(data).map_err(|msg| crate::Error::new(at, "E_IMAGE_FORMAT", msg))
}

impl Execution {
    pub(crate) fn read_image(&mut self, args: Vec<Value>, at: usize) -> Result<Value> {
        let image = self.read_resource(&args, at, "image", "E_IMAGE_PATH", "E_IMAGE_DISABLED")?;
        let (kind, w, h) = identify(&image.data, at)?;
        image.record(
            &mut self.host.image_resources,
            at,
            "E_IMAGE_PATH",
            "Image",
            json!({"format":kind,"width":w,"height":h}),
        )?;
        Ok(Value::bytes(image.data.clone()))
    }

    pub(crate) fn data_uri(&mut self, data: &[u8], at: usize) -> Result<String> {
        if data.len() > self.budget.limits.export_bytes {
            return Err(self.budget.exceeded(at, "export_bytes", data.len()));
        }
        self.budget.charge(at, 1 + data.len() / 64, 0)?;
        let (kind, _, _) = identify(data, at)?;
        let mut uri = format!("data:image/{kind};base64,");
        let size = uri.len() + 4 * data.len().div_ceil(3);
        if size > self.budget.limits.output {
            return Err(self.budget.exceeded(at, "output", size));
        }
        self.budget.charge(at, 1 + size / 64, size * 4)?;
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
        let mut vm = Execution::new(Default::default());
        let png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let bytes = STANDARD.decode(png).unwrap();
        assert_eq!(
            vm.data_uri(&bytes, 6).unwrap(),
            format!("data:image/png;base64,{png}")
        );
        let invalid = vm.data_uri(b"not-an-image", 6).unwrap_err();
        assert_eq!(invalid.code, "E_IMAGE_FORMAT");
        assert_eq!(invalid.at, 6);
        vm.budget.limits.output = bytes.len();
        assert_eq!(
            vm.data_uri(&bytes, 0).unwrap_err().details["budget"]["metric"],
            "output"
        );
        vm.budget.limits.export_bytes = bytes.len() - 1;
        assert_eq!(
            vm.data_uri(&bytes, 0).unwrap_err().details["budget"]["metric"],
            "export_bytes"
        );
    }
}
