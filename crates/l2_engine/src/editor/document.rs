//! The text of a scene file, and changes to the entities in it.

use std::{collections::BTreeSet, ops::Range};

use super::syntax::{self, Field, Kind, Node};
use crate::scene::format::{parse_part, quoted};

/// Where an entity is: its position in the scene, then among the children of that, and so
/// on. The children of a prefab come before those that the entity adds.
pub type Address = Vec<usize>;

#[derive(Clone, Debug)]
pub struct Document {
    text: String,
    root: Node,
}

/// An entity, and where its components are written.
#[derive(Clone, Debug)]
pub struct Item<'a> {
    file: &'a str,
    /// From the first prefab to what is written last.
    layers: Vec<&'a Node>,
    /// Whether the last layer belongs to this entity alone. Otherwise, everything about it is
    /// in a prefab.
    own: bool,
    /// Whether the prefab of its parent has it.
    pub inherited: bool,
}

/// Why something cannot be changed.
pub type Refusal = String;

/// Components are written in this order. Others come after these, and children at the end.
const ORDER: [&str; 4] = ["name", "prefab", "transform", "bone"];

impl Document {
    /// `None` if it is not a scene file.
    pub fn new(text: String) -> Option<Self> {
        let root = syntax::parse(&text)?;
        Some(Self { text, root })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// All prefabs and where they are written.
    fn prefab_nodes(&self) -> impl Iterator<Item = (String, &Node)> {
        let entries = match self.root.field("prefabs").map(|node| &node.kind) {
            Some(Kind::Map(entries)) => entries.as_slice(),
            _ => &[],
        };
        entries
            .iter()
            .map(|(name, prefab)| (unquoted(name.text(&self.text)), prefab))
    }

    pub fn prefabs(&self) -> Vec<String> {
        self.prefab_nodes().map(|(name, _)| name).collect()
    }

    pub fn materials(&self) -> Vec<String> {
        match self.root.field("materials").map(|node| &node.kind) {
            Some(Kind::Map(entries)) => {
                let names = entries.iter();
                names
                    .map(|(name, _)| unquoted(name.text(&self.text)))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn items(&self) -> Vec<Item<'_>> {
        let entities = self.root.field("entities").map_or(&[][..], Node::items);
        entities.iter().map(|node| self.item(node, true)).collect()
    }

    pub fn find(&self, address: &[usize]) -> Option<Item<'_>> {
        let (first, rest) = address.split_first()?;
        let entities = self.root.field("entities")?.items();
        let mut item = self.item(entities.get(*first)?, true);
        for index in rest {
            item = self.children(&item).into_iter().nth(*index)?;
        }
        Some(item)
    }

    fn item<'a>(&'a self, node: &'a Node, own: bool) -> Item<'a> {
        Item {
            file: &self.text,
            layers: self.layers(node),
            own,
            inherited: false,
        }
    }

    /// Everything that is written about the entity in this place.
    fn layers<'a>(&'a self, node: &'a Node) -> Vec<&'a Node> {
        let mut layers = vec![node];
        while let Some(name) = layers[layers.len() - 1].field("prefab") {
            let name = unquoted(name.text(&self.text));
            // Prefabs only use those above them, so this has an end.
            let before = layers[layers.len() - 1].span.start;
            let prefab = self.prefab_nodes().find(|(known, _)| *known == name);
            let is_first = layers.len() == 1;
            match prefab {
                Some((_, prefab)) if is_first || prefab.span.end <= before => layers.push(prefab),
                _ => break,
            }
        }
        layers.reverse();
        layers
    }

    /// In the same order as the engine spawns them.
    pub fn children<'a>(&'a self, item: &Item<'a>) -> Vec<Item<'a>> {
        let mut children: Vec<Item> = Vec::new();
        for (i, layer) in item.layers.iter().enumerate() {
            let own = item.own && i + 1 == item.layers.len();
            let inherited = children.len();
            for node in layer.field("children").map_or(&[][..], Node::items) {
                let mut child = self.item(node, own);
                let name = child.name();
                let mut before = children[..inherited].iter_mut();
                let known = before.find(|known| name.is_some() && known.name() == name);
                match known {
                    // This is about a child of the prefab.
                    Some(known) if node.field("prefab").is_none() => {
                        known.layers.push(node);
                        known.own = own;
                    }
                    Some(known) => {
                        child.inherited = true;
                        *known = child;
                    }
                    None => children.push(child),
                }
            }
            if !own {
                for child in &mut children {
                    child.inherited = true;
                }
            }
        }
        children
    }

    fn replaced(&self, span: Range<usize>, new: &str) -> String {
        syntax::replace(&self.text, span, new)
    }

    /// Gives an entity a component, or changes it. Returns the new text of the file.
    pub fn set_component(
        &self,
        address: &[usize],
        name: &str,
        value: &str,
    ) -> Result<String, Refusal> {
        let item = self.find(address).ok_or("it does not exist")?;
        let field = format!("{name}: {value}");
        let Some(node) = item.own_node() else {
            let Some(own_name) = item.name().filter(|_| self.is_unique(address)) else {
                return Err(
                    "this belongs to a prefab, and has no name of its own there. So \
                            a single entity cannot change it; change the prefab in the file"
                        .into(),
                );
            };
            let new = format!("(name: {}, {field})", quoted(&own_name));
            return self.add_child(&address[..address.len() - 1], &new);
        };
        if let Some(known) = node.field(name) {
            return Ok(self.replaced(known.span.clone(), value));
        }
        let rank = |name: &str| match name {
            "children" => usize::MAX,
            _ => ORDER
                .iter()
                .position(|known| *known == name)
                .unwrap_or(ORDER.len()),
        };
        let fields: &[Field] = match &node.kind {
            Kind::Fields(fields) => fields,
            _ => &[],
        };
        let before = fields
            .iter()
            .rposition(|known| rank(&known.name) <= rank(name));
        let index = before.map_or(0, |i| i + 1);
        Ok(syntax::insert(&self.text, node, index, &field))
    }

    /// Whether the name of a child of a prefab tells which one it is.
    fn is_unique(&self, address: &[usize]) -> bool {
        let Some((index, parent)) = address.split_last() else {
            return false;
        };
        let Some(parent) = self.find(parent) else {
            return false;
        };
        let children = self.children(&parent);
        let Some(child) = children.get(*index) else {
            return false;
        };
        let same = children
            .iter()
            .filter(|other| other.inherited && other.name() == child.name());
        same.count() == 1
    }

    /// Takes a component away, or gives the entity that of its prefab again.
    pub fn remove_component(&self, address: &[usize], name: &str) -> Result<String, Refusal> {
        let item = self.find(address).ok_or("it does not exist")?;
        let node = item.own_node();
        let fields = match node.map(|node| (node, &node.kind)) {
            Some((node, Kind::Fields(fields))) => Some((node, fields)),
            _ => None,
        };
        let found = fields.and_then(|(node, fields)| {
            let index = fields.iter().position(|known| known.name == name)?;
            Some((node, index))
        });
        let (node, index) = found.ok_or("the prefab has it, so it cannot be removed here")?;
        Ok(syntax::remove(&self.text, node, index))
    }

    /// At the end of the scene.
    pub fn add_entity(&self, entity: &str) -> Result<String, Refusal> {
        let Some(entities) = self.root.field("entities") else {
            let text = syntax::insert(&self.text, &self.root, usize::MAX, "entities: []");
            let document = Self::new(text).ok_or("this is not a scene")?;
            return match document.root.field("entities") {
                Some(_) => document.add_entity(entity),
                None => Err("this is not a scene".into()),
            };
        };
        Ok(syntax::insert(&self.text, entities, usize::MAX, entity))
    }

    pub fn add_child(&self, parent: &[usize], child: &str) -> Result<String, Refusal> {
        let item = self.find(parent).ok_or("it does not exist")?;
        match item.own_node().and_then(|node| node.field("children")) {
            Some(children) => Ok(syntax::insert(&self.text, children, usize::MAX, child)),
            None => self.set_component(parent, "children", &format!("[{child}]")),
        }
    }

    /// Where the entity is written, if it can be removed or copied.
    fn place(&self, address: &[usize]) -> Result<(&Node, usize), Refusal> {
        let gone = "it does not exist";
        let item = self.find(address).ok_or(gone)?;
        if item.inherited {
            return Err("this belongs to a prefab. Change the prefab in the file".into());
        }
        let node = item.own_node().ok_or(gone)?;
        let list = match address {
            [_] => self.root.field("entities"),
            [parent @ .., _] => {
                let parent = self.find(parent).ok_or(gone)?;
                parent.own_node().and_then(|node| node.field("children"))
            }
            [] => None,
        };
        let list = list.ok_or(gone)?;
        let index = list.items().iter().position(|known| known == node);
        Ok((list, index.ok_or(gone)?))
    }

    pub fn delete(&self, address: &[usize]) -> Result<String, Refusal> {
        let (list, index) = self.place(address)?;
        Ok(syntax::remove(&self.text, list, index))
    }

    /// Adds a copy right after the entity. Also returns where the copy is.
    pub fn duplicate(&self, address: &[usize]) -> Result<(String, Address), Refusal> {
        let (list, index) = self.place(address)?;
        let node = &list.items()[index];
        let mut copy = node.text(&self.text).to_owned();
        if let Some(name) = node.field("name") {
            let new = self.unused_name(&unquoted(name.text(&self.text)));
            let start = node.span.start;
            let span = name.span.start - start..name.span.end - start;
            copy = syntax::replace(&copy, span, &quoted(&new));
        }
        let text = syntax::insert(&self.text, list, index + 1, &copy);
        let mut address = address.to_vec();
        if let Some(last) = address.last_mut() {
            *last += 1;
        }
        Ok((text, address))
    }

    /// The same name with another number.
    fn unused_name(&self, name: &str) -> String {
        let mut names = BTreeSet::new();
        let mut items = self.items();
        while let Some(item) = items.pop() {
            names.extend(item.name());
            items.extend(self.children(&item));
        }
        let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
        let number: Option<u32> = name[base.len()..].parse().ok();
        let base = base.trim_end();
        let numbers = number.unwrap_or(1)..;
        let mut names_to_try = numbers.map(|number| format!("{base} {}", number.saturating_add(1)));
        names_to_try
            .find(|name| !names.contains(name))
            .unwrap_or_default()
    }
}

/// What a text in quotes means.
fn unquoted(text: &str) -> String {
    parse_part(text, text).unwrap_or_else(|_| text.to_owned())
}

impl<'a> Item<'a> {
    /// What is written about this entity alone.
    fn own_node(&self) -> Option<&'a Node> {
        self.layers.last().copied().filter(|_| self.own)
    }

    fn string(&self, component: &str) -> Option<String> {
        Some(unquoted(self.component(component)?))
    }

    pub fn name(&self) -> Option<String> {
        self.string("name")
    }

    /// The one that it uses directly.
    pub fn prefab(&self) -> Option<String> {
        self.string("prefab")
    }

    /// How the component is written. This may be in a prefab.
    pub fn component(&self, name: &str) -> Option<&'a str> {
        let mut layers = self.layers.iter().rev();
        let value = layers.find_map(|layer| layer.field(name))?;
        Some(value.text(self.file))
    }

    /// Whether the component is written for this entity alone.
    pub fn owns(&self, component: &str) -> bool {
        self.own_node()
            .is_some_and(|node| node.field(component).is_some())
    }

    /// Whether a prefab has the component.
    pub fn inherits(&self, component: &str) -> bool {
        let count = self.layers.len() - usize::from(self.own);
        self.layers[..count]
            .iter()
            .any(|layer| layer.field(component).is_some())
    }

    /// What to call it in a list.
    pub fn title(&self) -> String {
        const KINDS: [&str; 5] = ["light", "mesh", "model", "sound_source", "collider"];
        let kind = || {
            KINDS
                .into_iter()
                .find(|kind| self.component(kind).is_some())
        };
        self.name()
            .or_else(|| self.prefab())
            .unwrap_or_else(|| kind().unwrap_or("entity").replace('_', " "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"// What a scene.
(
    materials: {"wood": (roughness: 0.8)},
    prefabs: {
        // Made of wood.
        "crate": (mesh: (shape: Cube(size: 1), material: "wood"), collider: ()),
        "car": (
            rigid_body: (),
            children: [
                (name: "door", prefab: "crate", transform: (translation: (1, 0, 0))),
                (prefab: "crate"),
            ],
        ),
        "taxi": (prefab: "car", children: [(name: "sign", light: ())]),
    },
    entities: [
        // The first one.
        (prefab: "crate", transform: (translation: (1, 2, 3))), // right here
        (
            name: "crate 1",
            prefab: "crate", // like the others
            // It is heavy.
            collider: (density: 900),
        ),
        (prefab: "taxi", children: [(name: "door", bone: "x"), (light: ())]),
    ],
)
"#;

    fn document() -> Document {
        Document::new(FILE.into()).unwrap()
    }

    /// The lines that are different.
    fn difference(new: &str) -> (Vec<&'static str>, Vec<String>) {
        assert!(Document::new(new.into()).is_some(), "{new}");
        let mut old: Vec<_> = FILE.lines().collect();
        let mut new: Vec<_> = new.lines().map(str::to_owned).collect();
        while !old.is_empty() && !new.is_empty() && old[0] == new[0] {
            old.remove(0);
            new.remove(0);
        }
        while !old.is_empty() && !new.is_empty() && old.last() == new.last().map(|l| &**l).as_ref()
        {
            old.pop();
            new.pop();
        }
        (old, new)
    }

    #[test]
    fn entities_know_what_their_prefabs_have() {
        let document = document();
        assert_eq!(document.prefabs(), ["crate", "car", "taxi"]);
        assert_eq!(document.materials(), ["wood"]);
        let items = document.items();
        let titles: Vec<_> = items.iter().map(Item::title).collect();
        assert_eq!(titles, ["crate", "crate 1", "taxi"]);
        assert_eq!(items[1].component("collider"), Some("(density: 900)"));
        assert_eq!(items[0].component("collider"), Some("()"));
        assert!(items[1].owns("collider") && items[1].inherits("collider"));
        assert!(!items[1].owns("mesh") && !items[1].inherits("name"));

        let children = document.children(&items[2]);
        let titles: Vec<_> = children.iter().map(Item::title).collect();
        assert_eq!(titles, ["door", "crate", "sign", "light"]);
        let inherited: Vec<_> = children.iter().map(|child| child.inherited).collect();
        assert_eq!(inherited, [true, true, true, false]);
        assert_eq!(children[0].component("bone"), Some("\"x\""));
        assert!(children[0].component("mesh").is_some());
        assert_eq!(document.find(&[2, 2]).unwrap().title(), "sign");
        assert!(document.find(&[2, 4]).is_none() && document.find(&[3]).is_none());
    }

    #[test]
    fn components_change_where_they_are_written() {
        let document = document();
        let new = document.set_component(&[1], "collider", "()").unwrap();
        let (old, new) = difference(&new);
        assert_eq!(old, ["            collider: (density: 900),"]);
        assert_eq!(new, ["            collider: (),"]);

        let new = document.set_component(&[1], "transform", "(scale: 2)");
        let new = new.unwrap();
        let (old, new) = difference(&new);
        assert!(old.is_empty());
        assert_eq!(new, ["            transform: (scale: 2),"]);

        let new = document.set_component(&[0], "name", "\"a\"").unwrap();
        let (_, new) = difference(&new);
        let expected = "        (name: \"a\", prefab: \"crate\", \
                        transform: (translation: (1, 2, 3))), // right here";
        assert_eq!(new, [expected]);

        let new = document.remove_component(&[1], "collider").unwrap();
        assert_eq!(difference(&new).1, Vec::<String>::new());
        assert!(document.remove_component(&[1], "mesh").is_err());
    }

    #[test]
    fn children_of_prefabs_change_only_for_one_entity() {
        let document = document();
        // It is mentioned already.
        let text = document.set_component(&[2, 0], "light", "()").unwrap();
        assert!(text.contains(r#"[(name: "door", bone: "x", light: ()), (light: ())]"#));
        // And this one is not.
        let text = document.set_component(&[2, 2], "light", "(a: 1)").unwrap();
        assert!(text.contains(r#"(light: ()), (name: "sign", light: (a: 1))]"#));
        let changed = Document::new(text).unwrap();
        let sign = changed.find(&[2, 2]).unwrap();
        assert_eq!(sign.component("light"), Some("(a: 1)"));
        // Nothing can tell which one this is.
        assert!(document.set_component(&[2, 1], "light", "()").is_err());
        assert!(document.delete(&[2, 0]).is_err() && document.duplicate(&[2, 2]).is_err());
    }

    #[test]
    fn entities_come_and_go() {
        let document = document();
        let text = document.add_entity("(light: ())").unwrap();
        assert_eq!(
            difference(&text),
            (vec![], vec!["        (light: ()),".into()])
        );
        let text = Document::new(text).unwrap().delete(&[3]).unwrap();
        assert_eq!(text, FILE);

        let text = document.delete(&[0]).unwrap();
        let line =
            "        (prefab: \"crate\", transform: (translation: (1, 2, 3))), // right here";
        assert_eq!(difference(&text), (vec![line], vec![]));

        let text = document.add_child(&[1], "(light: ())").unwrap();
        assert_eq!(
            difference(&text).1,
            ["            children: [(light: ())],"]
        );
        let text = Document::new(text).unwrap().delete(&[1, 0]).unwrap();
        assert_eq!(difference(&text).1, ["            children: [],"]);

        let empty = Document::new("()".into()).unwrap();
        let text = empty.add_entity("(light: ())").unwrap();
        assert_eq!(Document::new(text).unwrap().items().len(), 1);
    }

    #[test]
    fn copies_get_a_name_of_their_own() {
        let document = document();
        let (text, address) = document.duplicate(&[1]).unwrap();
        assert_eq!(address, [2]);
        let copy = Document::new(text).unwrap();
        assert_eq!(copy.items().len(), 4);
        assert_eq!(copy.find(&[1]).unwrap().title(), "crate 1");
        assert_eq!(copy.find(&[2]).unwrap().title(), "crate 2");
        assert!(copy.text().matches("// It is heavy.").count() == 2);
        // Even if that one exists.
        let (text, _) = copy.duplicate(&[1]).unwrap();
        let copy = Document::new(text).unwrap();
        assert_eq!(copy.find(&[2]).unwrap().title(), "crate 3");
        // A child that the entity has added.
        let (text, address) = document.duplicate(&[2, 3]).unwrap();
        let copy = Document::new(text).unwrap();
        assert_eq!(
            (address, copy.children(&copy.items()[2]).len()),
            (vec![2, 4], 5)
        );
    }
}
