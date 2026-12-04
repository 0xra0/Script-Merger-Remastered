//! Shared mod ordering facts used by the merge UI and compiler tooling.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOrderSource {
    pub name: String,
    pub is_mod_io: bool,
    pub priority: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModOrderRelation {
    FirstLoadsAhead,
    SecondLoadsAhead,
    SameMod,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModOrderUncertainty {
    None,
    TiedPriorities,
    NonAsciiName,
    MissingModIoPriority,
    TiedModIoPriorities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModOrderFact {
    pub relation: ModOrderRelation,
    pub uncertainty: ModOrderUncertainty,
}

impl ModOrderFact {
    fn new(relation: ModOrderRelation, uncertainty: ModOrderUncertainty) -> Self {
        Self {
            relation,
            uncertainty,
        }
    }
}

pub fn file_precedence(first: &ModOrderSource, second: &ModOrderSource) -> ModOrderFact {
    if first.is_mod_io || second.is_mod_io {
        return mod_io_order(first, second);
    }
    if first.priority != second.priority {
        return by_priority(first, second);
    }
    by_name(first, second)
}

pub fn execution_order(first: &ModOrderSource, second: &ModOrderSource) -> ModOrderFact {
    if first.is_mod_io || second.is_mod_io {
        return mod_io_order(first, second);
    }
    if first.priority != second.priority {
        return by_priority(first, second);
    }
    if first.priority.is_some() {
        return ModOrderFact::new(
            ModOrderRelation::Unknown,
            ModOrderUncertainty::TiedPriorities,
        );
    }
    if !first.name.is_ascii() || !second.name.is_ascii() {
        return ModOrderFact::new(ModOrderRelation::Unknown, ModOrderUncertainty::NonAsciiName);
    }
    by_name(first, second)
}

fn mod_io_order(first: &ModOrderSource, second: &ModOrderSource) -> ModOrderFact {
    if first.is_mod_io != second.is_mod_io {
        return ahead(first.is_mod_io);
    }
    let (Some(first_priority), Some(second_priority)) = (first.priority, second.priority) else {
        return ModOrderFact::new(
            ModOrderRelation::Unknown,
            ModOrderUncertainty::MissingModIoPriority,
        );
    };
    if first_priority == second_priority {
        return ModOrderFact::new(
            ModOrderRelation::Unknown,
            ModOrderUncertainty::TiedModIoPriorities,
        );
    }
    ahead(first_priority < second_priority)
}

fn by_priority(first: &ModOrderSource, second: &ModOrderSource) -> ModOrderFact {
    match (first.priority, second.priority) {
        (Some(_), None) => ahead(true),
        (None, Some(_)) => ahead(false),
        (Some(first_priority), Some(second_priority)) => ahead(first_priority < second_priority),
        (None, None) => by_name(first, second),
    }
}

fn by_name(first: &ModOrderSource, second: &ModOrderSource) -> ModOrderFact {
    let first_lower = first.name.to_lowercase();
    let second_lower = second.name.to_lowercase();
    // .NET String.CompareOrdinal compares UTF-16 code units, not Unicode scalar values.
    match first_lower.encode_utf16().cmp(second_lower.encode_utf16()) {
        std::cmp::Ordering::Less => ahead(true),
        std::cmp::Ordering::Greater => ahead(false),
        std::cmp::Ordering::Equal => {
            ModOrderFact::new(ModOrderRelation::SameMod, ModOrderUncertainty::None)
        }
    }
}

fn ahead(first_is_ahead: bool) -> ModOrderFact {
    ModOrderFact::new(
        if first_is_ahead {
            ModOrderRelation::FirstLoadsAhead
        } else {
            ModOrderRelation::SecondLoadsAhead
        },
        ModOrderUncertainty::None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, is_mod_io: bool, priority: Option<i32>) -> ModOrderSource {
        ModOrderSource {
            name: name.to_owned(),
            is_mod_io,
            priority,
        }
    }

    #[test]
    fn assigned_priority_outranks_unassigned_priority() {
        let fact = file_precedence(
            &source("alpha", false, Some(5)),
            &source("beta", false, None),
        );
        assert_eq!(fact.relation, ModOrderRelation::FirstLoadsAhead);
    }

    #[test]
    fn mod_io_precedes_regular_mods() {
        let fact = file_precedence(
            &source("io", true, Some(9)),
            &source("regular", false, Some(1)),
        );
        assert_eq!(fact.relation, ModOrderRelation::FirstLoadsAhead);
    }

    #[test]
    fn execution_order_does_not_guess_tied_priorities() {
        let fact = execution_order(
            &source("alpha", false, Some(3)),
            &source("beta", false, Some(3)),
        );
        assert_eq!(fact.relation, ModOrderRelation::Unknown);
        assert_eq!(fact.uncertainty, ModOrderUncertainty::TiedPriorities);
    }
}
