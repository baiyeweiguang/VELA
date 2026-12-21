//! Evaluation of the closed VELA language. A visual statement can commit
//! geometry or sound; ordinary calls and function bodies evaluate data only.
mod binding;
mod call;
mod expr;
mod flow;
mod numeric;
pub use numeric::Numeric;
pub(crate) use numeric::SamplePlan;

use crate::syntax::{Expr, ExprKind};
use crate::{Env, Error, Result, Value, Vm};

/// A resolved lvalue keeps the identity of its receiver. The right-hand
/// expression may rebind the original variable before the write.
enum Reference {
    Name(Env, String),
    Property(Value, String),
}

impl Reference {
    fn read(&self, vm: &mut Vm, at: usize, allow_macro: bool) -> Result<Value> {
        match self {
            Self::Name(env, name) => {
                let v = env.get(name, at)?;
                if !allow_macro && matches!(&v, Value::Function(f) if f.is_macro) {
                    return Err(Error::new(
                        at,
                        "E_MACRO_CONTEXT",
                        "Macros can only be called as statements inside visual blocks",
                    ));
                }
                Ok(v)
            }
            Self::Property(object, key) => vm.get(object, key, at),
        }
    }

    fn write(self, vm: &mut Vm, value: Value, at: usize) -> Result<Value> {
        match self {
            Self::Name(env, name) => env.set(&name, value.clone(), at, false)?,
            Self::Property(object, key) => vm.put(&object, &key, value.clone(), at)?,
        }
        Ok(value)
    }
}

impl Vm {
    /// None represents a nullish short circuit. It is not an explicit JS
    /// undefined value until we reach the outermost optional chain node.
    fn reference(&mut self, expr: &Expr, env: &Env) -> Result<Option<Reference>> {
        match &expr.kind {
            ExprKind::Id(name) => Ok(Some(Reference::Name(env.clone(), name.clone()))),
            ExprKind::Get(base, key, optional) => {
                let Some(value) = self.eval_chain(base, env, false)? else {
                    return Ok(None);
                };
                if *optional && nullish(&value) {
                    return Ok(None);
                }
                let field = self.eval(key, env)?;
                let name = self.property_key(&field, expr.at)?;
                Ok(Some(Reference::Property(value, name)))
            }
            _ => Err(Error::new(expr.at, "E_PARSE", "Invalid assignment target")),
        }
    }

    fn target(&mut self, expr: &Expr, env: &Env) -> Result<Reference> {
        let target = self
            .reference(expr, env)?
            .ok_or_else(|| Error::new(expr.at, "E_PARSE", "Invalid assignment target"))?;
        // Resolve a lexical reference *before* evaluating the right-hand side.
        // A missing or uninitialized name must fail even on plain assignment.
        if let Reference::Name(e, name) = &target {
            e.get(name, expr.at)?;
        }
        Ok(target)
    }

    pub(crate) fn property_key(&mut self, value: &Value, at: usize) -> Result<String> {
        let key = self.text(value, at)?;
        self.charge(at, 1 + key.chars().count() / 64, 0)?;
        check_property(key, at)
    }

    fn field_key(&mut self, key: &Expr, env: &Env) -> Result<String> {
        if let ExprKind::Str(text) = &key.kind {
            check_property(text.clone(), key.at)
        } else {
            let value = self.eval(key, env)?;
            self.property_key(&value, key.at)
        }
    }
}

fn check_property(key: String, at: usize) -> Result<String> {
    if key == "__proto__" {
        Err(Error::new(
            at,
            "E_UNSUPPORTED",
            "Prototype operations are unsupported",
        ))
    } else {
        Ok(key)
    }
}

fn nullish(v: &Value) -> bool {
    matches!(v, Value::Undefined | Value::Null)
}

#[cfg(test)]
mod tests;
