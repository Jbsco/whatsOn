//! A text field that keeps what was typed (#317)

use dioxus::prelude::*;

/// What a field shows. The typed text stays for as long as it still means
/// the model's value, so a half-typed entry is never replaced by its parsed
/// form. Once the model changes some other way, its own text is shown.
pub fn shown_text(typed: Option<&str>, model: &str, normalize: impl Fn(&str) -> String) -> String {
    match typed {
        Some(text) if normalize(text) == model => text.to_string(),
        _ => model.to_string(),
    }
}

/// A one-line or multi-line text field over a parsed value.
///
/// `model` is the value's own text. `read` takes typed text and answers with
/// the text the model has once `on_edit` took it, and whether the typed text
/// parsed. It has to mirror what `on_edit` does, for text that does not parse
/// too. Text that does not parse stays in the field, outlined in red.
#[component]
pub fn TypedField(
    model: String,
    read: Callback<String, (String, bool)>,
    on_edit: EventHandler<String>,
    #[props(default)] placeholder: String,
    #[props(default)] title: String,
    #[props(default)] inputmode: String,
    /// Rows of a multi-line field. 0 makes a one-line field.
    #[props(default)]
    rows: u32,
) -> Element {
    let mut typed = use_signal(|| Option::<String>::None);
    let shown = shown_text(typed.read().as_deref(), &model, |text| {
        read.call(text.to_string()).0
    });
    let class = if read.call(shown.clone()).1 {
        ""
    } else {
        "field-invalid"
    };
    let edit = move |e: Event<FormData>| {
        typed.set(Some(e.value()));
        on_edit.call(e.value());
    };

    if rows > 0 {
        rsx! {
            textarea {
                class,
                rows,
                placeholder,
                title,
                value: "{shown}",
                oninput: edit,
            }
        }
    } else {
        rsx! {
            input {
                r#type: "text",
                class,
                placeholder,
                title,
                inputmode,
                value: "{shown}",
                oninput: edit,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minutes(text: &str) -> String {
        match text
            .trim()
            .strip_suffix('m')
            .and_then(|n| n.parse::<u32>().ok())
        {
            Some(n) => format!("{n}m"),
            None => "auto".into(),
        }
    }

    #[test]
    fn test_typed_text_stays_while_it_means_the_model() {
        // "3" on the way to "30m": the model reads "auto", the field keeps "3".
        assert_eq!(shown_text(Some("3"), "auto", minutes), "3");
        assert_eq!(shown_text(Some("30m "), "30m", minutes), "30m ");
    }

    #[test]
    fn test_model_text_returns_when_the_model_changed_elsewhere() {
        // Typed "30m", then the model was set to 45m by other means.
        assert_eq!(shown_text(Some("30m"), "45m", minutes), "45m");
        // Nothing typed yet: the model's own text.
        assert_eq!(shown_text(None, "auto", minutes), "auto");
    }
}
