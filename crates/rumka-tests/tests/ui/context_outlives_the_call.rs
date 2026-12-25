// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

use std::cell::RefCell;
use std::rc::Rc;

use rumka::Context;

fn main() {
    let kept: Rc<RefCell<Option<&Context<'_>>>> = Rc::default();
    let slot = Rc::clone(&kept);
    rumka::Interpreter::builder().register_with_context("keep", move |context: &Context<'_>| {
        *slot.borrow_mut() = Some(context);
    });
}
