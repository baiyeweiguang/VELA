//! Scripts use the linked entry's ordinary lexical scope and call machinery.
//! Only this target can stage text for the host to publish.
use super::*;

impl ir::Program {
    pub(super) fn script_entry(&self) -> Result<usize> {
        let entry = self
            .block
            .code
            .iter()
            .find(|s| s.names.iter().any(|n| n == "main"));
        let at = entry.map_or(0, |s| s.at);
        match entry.map(|s| &s.kind) {
            Some(StmtKind::Function {
                body,
                is_macro: false,
                ..
            }) if !body.fragment_factory() && self.exports.iter().any(|n| n == "main") => Ok(at),
            _ => Err(Error::new(
                at,
                "E_MODULE",
                "A script entry must declare export function main(args)",
            )),
        }
    }
}

impl Execution {
    /// Initialize dependencies once and call the entry with a fresh string array.
    /// Return the process status and complete UTF-8 stdout only on success.
    pub fn run_script(&mut self, program: &Program, args: Vec<String>) -> Result<(u8, Vec<u8>)> {
        self.with_program(Target::Script, program, |vm| {
            let at = program.entry().script_entry()?;
            let env = vm.initialize_script(program)?;
            let main = env.get("main", at)?;
            vm.budget.capacity(args.len(), at, args.len())?;
            let values = args
                .into_iter()
                .map(|s| vm.string(s, at))
                .collect::<Result<_>>()?;
            let status = match vm.call(main, vec![Value::array(values)], at)? {
                Value::Undefined => 0,
                Value::Num(n) if (0.0..=255.0).contains(&n) && n.fract() == 0.0 => n as u8,
                _ => {
                    return Err(Error::new(
                        at,
                        "E_TYPE",
                        "main must return an integer from 0 to 255 or undefined",
                    ))
                }
            };
            Ok((status, std::mem::take(&mut vm.host.stdout)))
        })
    }

    pub(super) fn initialize_script(&mut self, program: &Program) -> Result<Env> {
        let code = &program.entry().block.code;
        if let Some(stmt) = code.iter().find(|s| !modules::declaration(s)) {
            return Err(Error::new(
                stmt.at,
                "E_MODULE",
                "Use only imports, const and function or macro declarations at script scope",
            ));
        }
        let graph = program.graph();
        let env = self.run_project(graph, true)?;
        self.verify_build(None)?;
        Ok(env)
    }

    pub(crate) fn print_line(&mut self, args: &[Value], at: usize) -> Result<Value> {
        if self.target != Target::Script {
            return Err(Error::new(at, "E_MODULE", "println requires vela run"));
        }
        let [value] = args else {
            return Err(Error::new(at, "E_TYPE", "println expects one value"));
        };
        let text = self.text(value, at)?;
        let bytes = text.len() + 1;
        self.reserve(at, bytes)?;
        self.budget.charge(at, 1 + bytes / 64, bytes)?;
        self.host.stdout.extend_from_slice(text.as_bytes());
        self.host.stdout.push(b'\n');
        Ok(Value::Undefined)
    }
}
