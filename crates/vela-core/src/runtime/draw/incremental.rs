//! A matching statement can reuse its instructions if each captured global
//! still resolves to the same typed value graph. Locations and slot numbers
//! are local to a revision and are remapped separately.
use super::*;

impl<'s> Builder<'s> {
    pub(super) fn reuse(
        &mut self,
        prev: &DrawKernel,
        plan: &Lowered,
        at: usize,
        names: &'s [String],
        entry: &mut Block,
    ) -> Option<Lowered> {
        if self.work + plan.work > MAX_WORK {
            // Re-enter lowering to report the exact operation over budget.
            return None;
        }
        let mut reads = plan.reads.clone();
        let mut registers = HashMap::new();
        for (name, &old) in plan.reads.iter() {
            let new = *self.namespaces[0].globals.get(name.as_ref())?;
            // A parameter used as a loop bound must remain integral.
            if prev.code[old].code != self.code[new].code
                || (prev.integer_slots ^ self.integer_slots) & self.code[new].deps != 0
            {
                return None;
            }
            // Two aliases of one old register must still agree.
            if registers.insert(old, new).is_some_and(|r| r != new) {
                return None;
            }
            if old != new {
                *Arc::make_mut(&mut reads).get_mut(name).unwrap() = new;
            }
        }

        let start = self.code.len();
        let first = entry.len();
        let fix = Relocate {
            old_at: plan.at,
            new_at: at,
            old_start: plan.code.start,
            start,
            registers,
        };
        let ns = &mut self.namespaces[0];
        if names.len() != plan.bindings.len()
            || names.iter().any(|name| {
                ns.globals.contains_key(name.as_str()) || ns.functions.contains_key(name.as_str())
            })
        {
            return None;
        }
        let bindings: Box<[_]> = plan.bindings.iter().map(|&r| fix.reg(r)).collect();
        for (name, &reg) in names.iter().zip(&bindings) {
            ns.globals.insert(name, reg);
        }
        let moving = start != plan.code.start || fix.registers.iter().any(|(a, b)| a != b);
        for old in &prev.code[plan.code.clone()] {
            let mut inst = old.clone();
            inst.at = fix.position(old.at);
            if moving && !old.args.is_empty() {
                for arg in &mut Arc::make_mut(&mut inst.data).args {
                    *arg = fix.reg(*arg);
                }
            }
            self.code.push(inst);
        }
        entry.extend_from_slice(&prev.entry[plan.items.clone()]);
        fix.block(&mut entry[first..], moving);
        self.work += plan.work;
        Some(Lowered {
            at,
            code: start..self.code.len(),
            items: first..entry.len(),
            work: plan.work,
            bindings,
            reads,
        })
    }
}

struct Relocate {
    old_at: usize,
    new_at: usize,
    old_start: Reg,
    start: Reg,
    registers: HashMap<Reg, Reg>,
}
impl Relocate {
    fn position(&self, at: usize) -> usize {
        self.new_at.saturating_add(at - self.old_at)
    }

    fn reg(&self, r: Reg) -> Reg {
        if r < self.old_start {
            self.registers[&r]
        } else {
            self.start + (r - self.old_start)
        }
    }

    fn pose(&self, p: &mut Pose) {
        p.opacity = p.opacity.map(|r| self.reg(r));
    }

    fn block(&self, items: &mut [(usize, Item)], moving: bool) {
        for (at, item) in items {
            *at = self.position(*at);
            match item {
                Item::Draw(draw) => {
                    if moving {
                        let d = Arc::make_mut(draw);
                        for r in &mut d.geometry.args {
                            *r = self.reg(*r);
                        }
                        for r in [&mut d.fill, &mut d.stroke, &mut d.width]
                            .into_iter()
                            .flatten()
                        {
                            *r = self.reg(*r);
                        }
                        self.pose(&mut d.pose);
                    }
                }
                Item::Loop(_, lo, hi, body) => {
                    *lo = self.reg(*lo);
                    *hi = self.reg(*hi);
                    self.block(body, moving);
                }
                Item::Group(p, body) => {
                    self.pose(p);
                    self.block(body, moving);
                }
                Item::If(test, yes, no) => {
                    *test = self.reg(*test);
                    self.block(yes, moving);
                    self.block(no, moving);
                }
            }
        }
    }
}

/// Closed sibling blocks are constants. The program owns the exact same
/// columns consumed by observations, with no expanded instruction tree,
/// per-statement lookup table or per-engine page cache.
pub(in crate::runtime::draw) struct Pages {
    id: u64,
    ops: u64,
    pub(in crate::runtime::draw) columns: Arc<crate::scene::Columns>,
}

impl std::fmt::Debug for Pages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pages")
            .field("len", &self.columns.len())
            .finish()
    }
}

impl Pages {
    pub(super) fn lower(
        snapshot: &ir::pages::Paged,
        previous: Option<&DrawKernel>,
        stats: &mut Stats,
    ) -> Option<Self> {
        use crate::scene::Columns;
        let old = previous
            .and_then(|p| p.pages.as_ref())
            .filter(|p| Some(p.id) == snapshot.parent);
        let mut dir = old.map(|p| p.columns.pages.clone()).unwrap_or_default();
        let mut reused = old.map_or(0, |p| p.ops);
        let mut changes = vec![];
        let mut rows = 0;
        let mut ops = 0;
        let mut literals = HashMap::new();
        let count = snapshot.pages.len();
        let n = if old.is_some() {
            snapshot.changed.len()
        } else {
            count
        };
        for k in 0..n {
            let i = if old.is_some() {
                let (i, delta) = snapshot.changed[k];
                if delta.bytes != 0 && i + 1 < count {
                    dir.shift(i + 1, delta.bytes);
                }
                i
            } else {
                k
            };
            let (p, by) = snapshot.pages.get(i);
            let mut b = Builder {
                code: Vec::with_capacity(p.items.len() * 5),
                literals: std::mem::take(&mut literals),
                ..Default::default()
            };
            let mut entry = Block::with_capacity(p.items.len());
            for stmt in &p.items {
                b.statement(stmt, 0, &mut entry)?;
            }
            if entry.len() != p.items.len() {
                return None;
            }
            let page = eval::fold_page(&b.code, &entry)?;
            if let Some(old) = old {
                let prior = old.columns.pages.page(i);
                reused -= u64::from(prior.ops);
                for r in 0..entry.len() {
                    if page.shape(r) != prior.shape(r)
                        || page.args(r).map(f64::to_bits) != prior.args(r).map(f64::to_bits)
                        || page.material(r) != prior.material(r)
                    {
                        changes.push(i * ir::pages::PAGE + r);
                    }
                }
            }
            ops += u64::from(page.ops);
            rows += entry.len();
            dir.put(i, Arc::new(page), by.bytes);
            if b.literals.len() <= 4096 {
                literals = b.literals;
            }
        }
        if reused + ops + 2 > eval::MAX_OPS {
            return None;
        }
        stats.add("frontend_reused_ops", reused);
        stats.add("frontend_lowered_ops", ops);
        stats.add("draw_pages_reused", (count - n) as u64);
        stats.add("draw_pages_lowered", n as u64);
        stats.add("constant_rows", rows as u64);
        Some(Self {
            id: snapshot.id,
            ops: reused + ops,
            columns: Columns::seal(dir, snapshot.len, old.map(|p| p.columns.id()), changes),
        })
    }
}
