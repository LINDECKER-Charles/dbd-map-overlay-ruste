use leptos::prelude::*;
use leptos::text_prop::TextProp;

/// Screen heading: title (the page's only `h1`), intent sentence, and an
/// optional aside on the right of the title.
#[component]
pub fn PageHeader(
    #[prop(into)] title: TextProp,
    #[prop(into)] intent: TextProp,
    #[prop(optional)] aside: Option<AnyView>,
) -> impl IntoView {
    view! {
        <header class="page__tete">
            <div class="page__titre-ligne">
                <h1 class="t-ecran page__titre">{move || title.get().into_owned()}</h1>
                {aside}
            </div>
            <p class="page__intention">{move || intent.get().into_owned()}</p>
        </header>
    }
}
