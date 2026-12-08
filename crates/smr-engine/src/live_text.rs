//! `Localization/LiveText.cs` — binds controls to UiText translations and
//! reapplies them when the language changes.
//!
//! The C# registers bindings in `ConditionalWeakTable`s keyed by control
//! references; the Rust port keeps an ordered registry keyed by a caller
//! supplied target id plus the property name, with an explicit
//! `forget_target` replacing the weak-reference cleanup (documented
//! difference). The WinForms-specific overloads collapse into one `bind`
//! call per property name; combo-box rebuilding keeps the selected index.

use std::collections::HashMap;

/// `LiveText.TextBinding`: `last` records the text written by this binding.
/// A later assignment means the target is displaying something else, such as
/// a file path, and should stop receiving translations.
struct TextBinding {
    read: Box<dyn Fn() -> String>,
    write: Box<dyn FnMut(&str)>,
    render: Box<dyn Fn() -> String>,
    last: String,
}

/// The binding registry for one UI surface.
#[derive(Default)]
pub struct LiveText {
    targets: Vec<u64>,
    bindings: HashMap<u64, HashMap<String, TextBinding>>,
}

impl LiveText {
    pub fn new() -> Self {
        Self::default()
    }

    /// `LiveText.Live`: apply the bindings immediately.
    pub fn live(&mut self, target: u64, bind: impl FnOnce(&mut Self, u64)) {
        bind(self, target);
    }

    /// `Bind` for a named property.
    pub fn bind(
        &mut self,
        target: u64,
        property: &str,
        read: Box<dyn Fn() -> String>,
        write: Box<dyn FnMut(&str)>,
        render: Box<dyn Fn() -> String>,
    ) {
        let mut binding = TextBinding {
            read,
            write,
            render,
            last: String::new(),
        };
        binding.last = (binding.render)();
        (binding.write)(&binding.last);

        // Rebinding the same property replaces its previous translation.
        self.bindings
            .entry(target)
            .or_default()
            .insert(property.to_owned(), binding);
        if !self.targets.contains(&target) {
            self.targets.push(target);
        }
    }

    /// `BindText`.
    pub fn bind_text(
        &mut self,
        target: u64,
        read: Box<dyn Fn() -> String>,
        write: Box<dyn FnMut(&str)>,
        text: Box<dyn Fn() -> String>,
    ) {
        self.bind(target, "Text", read, write, text);
    }

    /// `BindItems`: keep the selected index when translated combo-box labels
    /// are rebuilt. The write closure receives the full item list joined by
    /// NUL bytes and is responsible for preserving the selection.
    pub fn bind_items(
        &mut self,
        target: u64,
        read: Box<dyn Fn() -> String>,
        write: Box<dyn FnMut(&str)>,
        render: Box<dyn Fn() -> String>,
    ) {
        self.bind(target, "Items", read, write, render);
    }

    /// `LiveText.ApplyLanguage`: the caller applies the language pack to
    /// UiText first; this refreshes every bound target.
    pub fn apply_language(&mut self) {
        self.refresh();
    }

    /// `RefreshLiveText`: copy the bindings under the lock, then update
    /// targets after releasing it. In the Rust port the registry owns the
    /// bindings directly; the ownership check runs per binding.
    pub fn refresh(&mut self) {
        // Drop targets the caller released (the weak-reference cleanup).
        self.targets
            .retain(|target| self.bindings.contains_key(target));

        let targets: Vec<u64> = self.targets.clone();

        for target in targets {
            let Some(properties) = self.bindings.get_mut(&target) else {
                continue;
            };

            for binding in properties.values_mut() {
                // A later assignment replaces the translated label, for
                // example with a file path.
                if (binding.read)() != binding.last {
                    continue;
                }

                binding.last = (binding.render)();
                (binding.write)(&binding.last);
            }
        }
    }

    /// Replaces the weak-reference cleanup: a closed window forgets its
    /// bindings.
    pub fn forget_target(&mut self, target: u64) {
        self.bindings.remove(&target);
        self.targets.retain(|existing| *existing != target);
    }

    pub fn is_bound(&self, target: u64, property: &str) -> bool {
        self.bindings
            .get(&target)
            .is_some_and(|properties| properties.contains_key(property))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A fake control with a text and a placeholder property.
    #[derive(Default)]
    struct FakeControl {
        text: RefCell<String>,
        /// The C# control exposes a placeholder property the reader visits.
        #[allow(dead_code)]
        placeholder: RefCell<String>,
    }

    #[test]
    fn bind_writes_the_initial_render_and_rebind_replaces() {
        let control = Rc::new(FakeControl::default());
        let mut live = LiveText::new();

        let reader = Rc::clone(&control);
        let writer = Rc::clone(&control);
        live.bind_text(
            1,
            Box::new(move || reader.text.borrow().clone()),
            Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
            Box::new(|| "Initial".to_owned()),
        );

        assert_eq!(control.text.borrow().as_str(), "Initial");
        assert!(live.is_bound(1, "Text"));

        // Rebinding replaces the previous translation.
        let reader = Rc::clone(&control);
        let writer = Rc::clone(&control);
        live.bind_text(
            1,
            Box::new(move || reader.text.borrow().clone()),
            Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
            Box::new(|| "Replaced".to_owned()),
        );
        assert_eq!(control.text.borrow().as_str(), "Replaced");
        assert!(live.is_bound(1, "Text"));
    }

    #[test]
    fn refresh_reapplies_translations_when_the_language_changes() {
        let control = Rc::new(FakeControl::default());
        let mut live = LiveText::new();

        let reader = Rc::clone(&control);
        let writer = Rc::clone(&control);
        live.bind_text(
            1,
            Box::new(move || reader.text.borrow().clone()),
            Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
            Box::new(|| format!("Label ({})", current_language())),
        );

        assert_eq!(control.text.borrow().as_str(), "Label (en)");

        set_current_language("de");
        live.apply_language();
        assert_eq!(control.text.borrow().as_str(), "Label (de)");

        set_current_language("en");
        live.apply_language();
        assert_eq!(control.text.borrow().as_str(), "Label (en)");
    }

    fn current_language() -> String {
        LANGUAGE.with(|language| language.borrow().clone())
    }

    thread_local! {
        static LANGUAGE: RefCell<String> = RefCell::new("en".to_owned());
    }

    fn set_current_language(language: &str) {
        LANGUAGE.with(|cell| *cell.borrow_mut() = language.to_owned());
    }

    #[test]
    fn an_external_assignment_stops_the_translations() {
        let control = Rc::new(FakeControl::default());
        let mut live = LiveText::new();

        let reader = Rc::clone(&control);
        let writer = Rc::clone(&control);
        live.bind_text(
            1,
            Box::new(move || reader.text.borrow().clone()),
            Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
            Box::new(|| "Translated".to_owned()),
        );

        // The control now shows a file path instead of the translation.
        *control.text.borrow_mut() = "merged\\file.ws".to_owned();

        live.apply_language();
        assert_eq!(control.text.borrow().as_str(), "merged\\file.ws");

        // Restoring the exact translated text re-enables the binding.
        *control.text.borrow_mut() = "Translated".to_owned();
        live.apply_language();
        assert_eq!(control.text.borrow().as_str(), "Translated");
    }

    #[test]
    fn bind_items_keeps_the_selection_within_bounds() {
        // The item list round-trips through NUL-joined strings like the C#
        // Items binding, and the write preserves the selected index.
        struct ComboBox {
            items: Vec<String>,
            selected: Option<usize>,
        }

        let combo = Rc::new(RefCell::new(ComboBox {
            items: vec!["Alpha".to_owned(), "Beta".to_owned()],
            selected: Some(1),
        }));
        let mut live = LiveText::new();

        let reader = Rc::clone(&combo);
        let writer = Rc::clone(&combo);
        live.bind_items(
            7,
            Box::new(move || reader.borrow().items.join("\0")),
            Box::new(move |value: &str| {
                let mut combo = writer.borrow_mut();
                let selected = combo.selected.unwrap_or(0);
                combo.items = value.split('\0').map(str::to_owned).collect();
                combo.selected = Some(selected.min(combo.items.len().saturating_sub(1)));
            }),
            Box::new(|| "Alpha\0Beta".to_owned()),
        );

        // A language change shortens the list; the selection clamps.
        let writer = Rc::clone(&combo);
        let mut live_inner = live;
        live_inner.bindings.get_mut(&7).unwrap().insert(
            "Items".to_owned(),
            TextBinding {
                read: Box::new(|| "".to_owned()),
                write: Box::new(move |value| {
                    let mut combo = writer.borrow_mut();
                    let selected = combo.selected.unwrap_or(0);
                    combo.items = value.split('\0').map(str::to_owned).collect();
                    combo.selected = Some(selected.min(combo.items.len().saturating_sub(1)));
                }),
                render: Box::new(|| "Only".to_owned()),
                last: String::new(),
            },
        );
        live_inner.refresh();

        let combo = combo.borrow();
        assert_eq!(combo.items, vec!["Only".to_owned()]);
        assert_eq!(combo.selected, Some(0));
    }

    #[test]
    fn forget_target_drops_the_bindings() {
        let control = Rc::new(FakeControl::default());
        let mut live = LiveText::new();

        let reader = Rc::clone(&control);
        let writer = Rc::clone(&control);
        live.bind_text(
            3,
            Box::new(move || reader.text.borrow().clone()),
            Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
            Box::new(|| "Translated".to_owned()),
        );
        live.bind(
            3,
            "PlaceholderText",
            Box::new(String::new),
            Box::new(|_| {}),
            Box::new(|| "Hint".to_owned()),
        );

        assert!(live.is_bound(3, "Text"));
        assert!(live.is_bound(3, "PlaceholderText"));

        live.forget_target(3);
        assert!(!live.is_bound(3, "Text"));
        assert!(!live.is_bound(3, "PlaceholderText"));

        // A refresh after forgetting is a no-op.
        live.refresh();
    }

    #[test]
    fn live_applies_bindings_immediately() {
        let control = Rc::new(FakeControl::default());
        let mut live = LiveText::new();

        live.live(5, |live, target| {
            let reader = Rc::clone(&control);
            let writer = Rc::clone(&control);
            live.bind_text(
                target,
                Box::new(move || reader.text.borrow().clone()),
                Box::new(move |value| *writer.text.borrow_mut() = value.to_owned()),
                Box::new(|| "Immediate".to_owned()),
            );
        });

        assert_eq!(control.text.borrow().as_str(), "Immediate");
    }
}
