use super::*;
pub(crate) fn module_diagnostic(vm: &Execution, mut e: crate::Error) -> Error {
    if vm.sources.is_empty() {
        return diagnostic("", e);
    }
    let mut file = e.file.unwrap_or(vm.file);
    if file != 0 {
        if let Some(src) = vm.sources.get(file) {
            let pos = src.position(e.at.min(src.text.chars().count()));
            e.message = format!(
                "{}:{}:{} {}",
                src.name, pos["line"], pos["column"], e.message
            );
        }
        while let Some(Some((parent, at))) = vm.via.get(file) {
            e.at = *at;
            file = *parent;
        }
    }
    diagnostic(&vm.sources[0].text, e)
}
fn diagnostic(source: &str, e: crate::Error) -> Error {
    let byte = source
        .char_indices()
        .nth(e.at)
        .map_or(source.len(), |(i, _)| i);
    Error::new(&e.code, e.message, byte)
}
pub use crate::program::source_error;
pub fn seconds(t: f64) -> crate::Result<Time> {
    use num_traits::ToPrimitive;
    let err = || {
        crate::Error::new(
            0,
            "E_TIME",
            "Expected a nonnegative representable timestamp",
        )
    };
    if !t.is_finite() || t < 0. {
        return Err(err());
    }
    let q = crate::time::seconds(t);
    Ok(Time(
        q.numer().to_i64().ok_or_else(err)?,
        q.denom().to_u64().ok_or_else(err)?,
    ))
}
