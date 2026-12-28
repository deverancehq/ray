//! `match` lowering. The subject is held in a slot while an arm runs.
use crate::function::{Lowering, Slot};
use rose_hir::{Block, Expr, LocalId, Type, UnionArm};

impl Lowering<'_, '_> {
    pub fn match_union(&mut self, subject: &Expr, arms: &[UnionArm]) {
        self.scopes.push(Vec::new());
        let held = self.hidden(&subject.ty);
        let v = self.value(subject);
        self.store(&v, &held.pointer);
        let done = self.body.label("endmatch");
        self.variant_arms(&held, arms, &done);
        self.body.start(&done);
        self.close_scope();
    }

    /// Dispatches on the tag of the union in `held`; every path ends at `done`.
    fn variant_arms(&mut self, held: &Slot, arms: &[UnionArm], done: &str) {
        for arm in arms {
            let next = self.body.label("case");
            if let Some(variant) = arm.variant {
                let object = self.load(&held.pointer);
                let tag_at = self.field_pointer(&object, 0, 1);
                let tag = self.load(&tag_at);
                let here = self.body.label("arm");
                let is = self.body.value(format!("icmp eq i64 {tag}, {variant}"));
                self.body.branch(&is, &here, &next);
                self.body.start(&here);
            }
            let object = self.load(&held.pointer);
            for (i, binding) in arm.bindings.iter().enumerate() {
                let Some(local) = binding else { continue };
                let slot = self.local_slot(*local);
                let value = if arm.variant.is_some() {
                    // Fields follow the tag.
                    let at = self.field_pointer(&object, i, 2);
                    self.load(&at)
                } else {
                    object.clone()
                };
                self.retain(&value, &slot.ty);
                self.store(&value, &slot.pointer);
            }
            self.block(&arm.body);
            self.body.jump(done);
            self.body.start(&next);
            if arm.variant.is_none() {
                break;
            }
        }
        self.body.jump(done);
    }

    pub fn match_optional(&mut self, subject: &Expr, binding: Option<LocalId>, some: &Block, none: &Block) {
        self.scopes.push(Vec::new());
        let held = self.hidden(&subject.ty);
        let v = self.value(subject);
        self.store(&v, &held.pointer);
        let (present, absent, done) = (self.body.label("some"), self.body.label("none"), self.body.label("endmatch"));
        self.body.branch_nonzero(&v, &present, &absent);
        self.body.start(&present);
        if let Some(local) = binding {
            let slot = self.local_slot(local);
            let at = self.field_pointer(&v, 0, 1);
            let inner = self.load(&at);
            self.retain(&inner, &slot.ty);
            self.store(&inner, &slot.pointer);
        }
        self.block(some);
        self.body.jump(&done);
        self.body.start(&absent);
        self.block(none);
        self.body.jump(&done);
        self.body.start(&done);
        self.close_scope();
    }

    pub fn match_result(&mut self, call: &Expr, ok: Option<LocalId>, success: &Block, arms: &[UnionArm]) {
        let (result, error) = self.fallible(call);
        let ty = call.fails.clone().unwrap_or(Type::Unknown);
        let (failed, passed, done) =
            (self.body.label("failed"), self.body.label("passed"), self.body.label("endmatch"));
        self.body.branch_nonzero(&error, &failed, &passed);

        self.body.start(&passed);
        match ok {
            Some(local) => {
                let slot = self.local_slot(local);
                self.store(&result, &slot.pointer);
            }
            None => self.release(&result, &call.ty),
        }
        self.block(success);
        self.body.jump(&done);

        self.body.start(&failed);
        self.scopes.push(Vec::new());
        let held = self.hidden(&ty);
        self.store(&error, &held.pointer);
        let handled = self.body.label("handled");
        self.variant_arms(&held, arms, &handled);
        self.body.start(&handled);
        self.close_scope();
        self.body.jump(&done);
        self.body.start(&done);
    }

    pub fn match_literal(&mut self, subject: &Expr, arms: &[(Expr, Block)], default: &Block) {
        self.scopes.push(Vec::new());
        let held = self.hidden(&subject.ty);
        let v = self.value(subject);
        self.store(&v, &held.pointer);
        let done = self.body.label("endmatch");
        for (literal, block) in arms {
            let (here, next) = (self.body.label("arm"), self.body.label("case"));
            let expected = self.value(literal);
            let equal = self.binary(rose_hir::BinaryOp::Equal, &v, &expected, &subject.ty, literal.span);
            self.release(&expected, &literal.ty);
            self.body.branch_nonzero(&equal, &here, &next);
            self.body.start(&here);
            self.block(block);
            self.body.jump(&done);
            self.body.start(&next);
        }
        self.block(default);
        self.body.jump(&done);
        self.body.start(&done);
        self.close_scope();
    }
}
