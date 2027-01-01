//! Transform queries use the current pose at the observation time.
use super::*;
use crate::builtins::Matrix;
impl Execution {
    pub(crate) fn transform_query(
        &mut self,
        name: &str,
        args: Vec<Value>,
        at: usize,
    ) -> Result<Value> {
        if !args.is_empty() {
            return Err(Error::new(
                at,
                "E_TYPE",
                "Current transform queries take no arguments",
            ));
        }
        if !self.document.canvas_active {
            return Err(Error::new(
                at,
                "E_TYPE",
                "Query the current transform inside an svg canvas",
            ));
        }
        self.budget.charge(at, 16, 768)?;
        let mut result = Matrix::default();
        for index in (0..self.document.parents.len()).rev() {
            self.budget.charge(at, 16, 768)?;
            let node = &self.document.parents[index];
            if let Some(text) = node
                .attrs
                .get("transform")
                .filter(|_| node.namespace == SVG)
            {
                let offset = node.offsets.get("transform").copied().unwrap_or(node.at);
                let m = Matrix::parse(text, offset).map_err(|mut e| {
                    e.code = "E_SVG_VALUE".into();
                    e
                })?;
                self.budget.charge(at, text.chars().count(), 768)?;
                result = m.mul(&result, at)?;
            }
            if name == "getLocalMatrix" {
                break;
            }
        }
        Ok(Value::Matrix(Rc::new(result)))
    }
}
