//! Finds out whether new code can work with the memory of the old one.
//!
//! That depends on how types are laid out, and on what is in the tables of `dyn` objects. The
//! compiler decides both from the definitions of types and traits, always in the same way. So
//! new code fits if all definitions are the same. The bodies of functions do not matter.
//!
//! In case of doubt, this says that something is different. Then the game only starts again.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::{
    Attribute, ImplItem, Item, ItemMacro, ItemUse, Signature, TraitItem, UseTree,
    visit::{self, Visit},
};

/// Every definition that matters, by where it is.
pub type Definitions = BTreeMap<String, String>;

/// Something that only matters if a definition mentions it.
struct Helper {
    place: String,
    name: String,
    text: TokenStream,
}

#[derive(Default)]
struct Finder {
    /// The file and the modules in it.
    place: String,
    found: Definitions,
    /// All names in `found`.
    mentioned: BTreeSet<String>,
    helpers: Vec<Helper>,
}

/// `None` if a file contains something that is not Rust.
pub fn definitions(sources: &BTreeMap<PathBuf, String>) -> Option<Definitions> {
    let mut finder = Finder::default();
    for (path, source) in sources {
        finder.place = path.display().to_string();
        finder.visit_file(&syn::parse_file(source).ok()?);
    }
    // They can mention each other.
    loop {
        let helpers = std::mem::take(&mut finder.helpers);
        let (needed, others): (Vec<_>, _) = helpers
            .into_iter()
            .partition(|helper| finder.mentioned.contains(&helper.name));
        finder.helpers = others;
        if needed.is_empty() {
            return Some(finder.found);
        }
        for Helper { place, name, text } in needed {
            finder.place = place;
            finder.define("helper", &name, text);
        }
    }
}

impl Finder {
    fn define(&mut self, kind: &str, name: &str, text: TokenStream) {
        collect_names(text.clone(), &mut self.mentioned);
        let key = format!("{} {kind} {name}", self.place);
        // The same name can be used in several functions.
        let all = self.found.entry(key).or_default();
        all.push_str(&text.to_string());
        all.push('\n');
    }

    fn help(&mut self, name: String, text: TokenStream) {
        self.helpers.push(Helper {
            place: self.place.clone(),
            name,
            text,
        });
    }

    fn import(&mut self, item: &ItemUse) {
        let mut next = vec![(String::new(), &item.tree)];
        while let Some((path, tree)) = next.pop() {
            let (name, text) = match tree {
                UseTree::Path(part) => {
                    next.push((format!("{path}{}::", part.ident), &part.tree));
                    continue;
                }
                UseTree::Group(group) => {
                    next.extend(group.items.iter().map(|tree| (path.clone(), tree)));
                    continue;
                }
                UseTree::Name(name) => (name.ident.to_string(), name.ident.to_string()),
                UseTree::Rename(name) => (name.rename.to_string(), name.ident.to_string()),
                // Nobody knows what it brings.
                UseTree::Glob(_) => {
                    self.define("import", &path, "*".parse().unwrap_or_default());
                    continue;
                }
            };
            let text = format!("{path}{text}").parse::<TokenStream>();
            self.help(name, text.unwrap_or_default());
        }
    }

    fn call_macro(&mut self, item: &ItemMacro) {
        // It can contain anything, also the definition of types.
        let name = item.ident.as_ref().map(ToString::to_string);
        self.define("macro", &name.unwrap_or_default(), item.to_token_stream());
    }
}

impl<'ast> Visit<'ast> for Finder {
    fn visit_item(&mut self, item: &'ast Item) {
        if is_only_for_tests(item) {
            return;
        }
        match item {
            Item::Struct(item) => {
                let mut item = item.clone();
                simplify(&mut item.attrs);
                let fields = item.fields.iter_mut();
                fields.for_each(|field| simplify(&mut field.attrs));
                self.define("type", &item.ident.to_string(), item.to_token_stream());
            }
            Item::Enum(item) => {
                let mut item = item.clone();
                simplify(&mut item.attrs);
                for variant in &mut item.variants {
                    simplify(&mut variant.attrs);
                    let fields = variant.fields.iter_mut();
                    fields.for_each(|field| simplify(&mut field.attrs));
                }
                self.define("type", &item.ident.to_string(), item.to_token_stream());
            }
            Item::Union(item) => {
                self.define("type", &item.ident.to_string(), item.to_token_stream());
            }
            Item::Trait(item) => {
                // Only which functions there are, in which order.
                let mut short = item.clone();
                simplify(&mut short.attrs);
                for part in &mut short.items {
                    match part {
                        TraitItem::Fn(function) => {
                            simplify(&mut function.attrs);
                            function.default = None;
                        }
                        TraitItem::Type(part) => simplify(&mut part.attrs),
                        TraitItem::Const(part) => simplify(&mut part.attrs),
                        _ => {}
                    }
                }
                self.define("trait", &item.ident.to_string(), short.to_token_stream());
            }
            Item::Type(item) => {
                self.help(item.ident.to_string(), join(&item.generics, &item.ty));
            }
            Item::Const(item) => {
                self.help(item.ident.to_string(), join(&item.ty, &item.expr));
            }
            Item::Fn(item) if item.sig.constness.is_some() => self.compute(&item.sig, &item.block),
            Item::Use(item) => self.import(item),
            Item::Macro(item) => self.call_macro(item),
            Item::Mod(item) => {
                let mut attributes = item.attrs.clone();
                simplify(&mut attributes);
                if attributes.iter().any(|a| a.path().is_ident("cfg")) || has_path(&item.attrs) {
                    self.define(
                        "module",
                        &item.ident.to_string(),
                        quote::quote!(#(#attributes)*),
                    );
                }
                let outside = self.place.clone();
                self.place += &format!("::{}", item.ident);
                visit::visit_item(self, &Item::Mod(item.clone()));
                self.place = outside;
                return;
            }
            _ => {}
        }
        // Functions can contain types as well.
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        match item {
            ImplItem::Type(item) => self.help(item.ident.to_string(), item.ty.to_token_stream()),
            ImplItem::Const(item) => self.help(item.ident.to_string(), join(&item.ty, &item.expr)),
            ImplItem::Fn(item) if item.sig.constness.is_some() => {
                self.compute(&item.sig, &item.block);
            }
            ImplItem::Macro(item) => self.define("macro", "", item.to_token_stream()),
            _ => {}
        }
        visit::visit_impl_item(self, item);
    }
}

impl Finder {
    /// A function that can decide how long an array is.
    fn compute(&mut self, signature: &Signature, body: &syn::Block) {
        self.help(signature.ident.to_string(), join(signature, body));
    }
}

fn join(a: impl ToTokens, b: impl ToTokens) -> TokenStream {
    quote::quote!(#a #b)
}

/// Only keeps what changes types.
fn simplify(attributes: &mut Vec<Attribute>) {
    attributes.retain(|attribute| {
        let matters = ["repr", "cfg", "cfg_attr", "path"];
        matters.iter().any(|name| attribute.path().is_ident(name))
    });
}

/// Those are never part of the running game.
fn is_only_for_tests(item: &Item) -> bool {
    let attributes = match item {
        Item::Mod(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        _ => return false,
    };
    let test: Attribute = syn::parse_quote!(#[cfg(test)]);
    attributes.contains(&test)
}

fn has_path(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|a| a.path().is_ident("path"))
}

fn collect_names(text: TokenStream, names: &mut BTreeSet<String>) {
    for token in text {
        match token {
            TokenTree::Ident(name) => {
                names.insert(name.to_string());
            }
            TokenTree::Group(group) => collect_names(group.stream(), names),
            _ => {}
        }
    }
}

/// The names of what is different, for the terminal.
pub fn differences(old: &Definitions, new: &Definitions) -> Vec<String> {
    let keys: BTreeSet<_> = old.keys().chain(new.keys()).collect();
    let changed = keys
        .into_iter()
        .filter(|key| old.get(*key) != new.get(*key));
    let name = |key: &String| key.rsplit(' ').next().unwrap_or(key).to_owned();
    changed.map(name).filter(|name| !name.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> Definitions {
        let sources = [("lib.rs".into(), source.to_owned())];
        definitions(&sources.into()).unwrap()
    }

    #[track_caller]
    fn check(same: bool, old: &str, new: &str) {
        let differences = differences(&read(old), &read(new));
        assert_eq!(differences.is_empty(), same, "{differences:?}");
        assert_eq!(read(old) == read(new), same);
    }

    #[test]
    fn code_can_change_without_changing_types() {
        let old = "struct A { x: f32 }
            impl A { fn f(&self) -> f32 { self.x } }
            const SPEED: f32 = 3.0;
            trait T { fn g(&self) { a() } }";
        let new = "/// Something.
            #[derive(Debug)] struct A { /** The place. */ x: f32 }
            use std::fmt::Write;
            type Short<'a> = &'a A;
            impl A { fn f(&self) -> f32 { println!(); let c = |x: f32| x * 2.0; c(self.x) }
                fn more(&self) {} }
            const SPEED: f32 = 4.0;
            trait T { fn g(&self) { b() } }
            #[cfg(test)] mod tests { struct B; }";
        check(true, old, new);
    }

    #[test]
    fn types_are_different_if_their_parts_are() {
        let old = "struct A { x: f32, y: f32 } enum B { C(A), D }";
        check(false, old, "struct A { y: f32, x: f32 } enum B { C(A), D }");
        check(false, old, "struct A { x: f32, y: f64 } enum B { C(A), D }");
        check(false, old, "struct A { x: f32, y: f32 } enum B { D, C(A) }");
        check(false, old, "struct A { x: f32, y: f32 }");
        check(
            false,
            old,
            "#[repr(C)] struct A { x: f32, y: f32 } enum B { C(A), D }",
        );
        // Another module means another type.
        check(
            false,
            old,
            "mod m { struct A { x: f32, y: f32 } } enum B { C(A), D }",
        );
    }

    #[test]
    fn whatever_types_are_made_of_matters_too() {
        let old = "use a::X; use a::{Y, Z as W};
            const N: usize = M + 1; const M: usize = size(); const fn size() -> usize { 3 }
            type Number = f32;
            struct A { x: X, list: [Number; N], w: W }";
        check(true, old, &old.replace("Y", "Q"));
        check(false, old, &old.replace("use a::X", "use b::X"));
        check(false, old, &old.replace("Z as W", "V as W"));
        check(false, old, &old.replace("= f32", "= f64"));
        check(false, old, &old.replace("{ 3 }", "{ 4 }"));
        check(false, old, &old.replace("use a::X", "use a::X; use c::*"));
    }

    #[test]
    fn tables_and_macros_matter() {
        let old = "trait T { fn a(&self); fn b(&self); }";
        check(false, old, "trait T { fn b(&self); fn a(&self); }");
        check(false, old, "trait T: S { fn a(&self); fn b(&self); }");
        let old = "macro_rules! m { () => { struct A(u8); } } m!();";
        check(false, old, &old.replace("u8", "u16"));
        // Types can be anywhere.
        let old = "fn f() { struct A(u8); if true { enum B { C } } }";
        check(true, old, &old.replace("true", "false"));
        check(false, old, &old.replace("u8", "u16"));
        check(false, old, &old.replace("{ C }", "{ C, D }"));
    }

    #[test]
    fn what_is_not_rust_is_not_compared() {
        let sources = [("lib.rs".into(), "struct A {".to_owned())];
        assert_eq!(definitions(&sources.into()), None);
    }
}
