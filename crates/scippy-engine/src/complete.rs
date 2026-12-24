//! Complete facts: linked facts of a project that lost nothing.
//!
//! A mode that must not publish partial facts takes this type. It cannot get one from facts
//! that have a loss, so it does not check again.

use scippy_model::{InputLoss, input_complete};

use crate::link::LinkedFacts;

/// Linked facts with no input loss.
pub struct CompleteFacts<'a>(LinkedFacts<'a>);

/// Linked facts that lost input. The facts and the losses stay available.
pub struct Incomplete<'a> {
    pub facts: LinkedFacts<'a>,
    pub losses: Vec<InputLoss>,
}

impl<'a> LinkedFacts<'a> {
    /// The facts as complete facts, or the losses.
    pub fn complete(self) -> Result<CompleteFacts<'a>, Incomplete<'a>> {
        if input_complete(self.losses()) {
            Ok(CompleteFacts(self))
        } else {
            let losses = self.losses().to_vec();
            Err(Incomplete {
                facts: self,
                losses,
            })
        }
    }
}

impl<'a> CompleteFacts<'a> {
    pub fn facts(&self) -> &LinkedFacts<'a> {
        &self.0
    }
}
