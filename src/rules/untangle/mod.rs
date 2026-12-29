pub mod dotted_symbol_alias;

use crate::registry::RuleMeta;
pub const TYPED_RULES: &[&RuleMeta] = &[&dotted_symbol_alias::RULE];
