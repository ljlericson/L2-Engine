//! Reads and writes the text of scene files, without knowing the components.

use std::{fmt, marker::PhantomData};

use l2_render::Material;
use ron::{
    Options,
    error::{Position, SpannedError},
    extensions::Extensions,
    ser::PrettyConfig,
    value::RawValue,
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeSeed, MapAccess, Visitor},
};

#[derive(Deserialize)]
#[serde(rename = "Scene", default, deny_unknown_fields)]
pub struct SceneFile<'a> {
    /// The textures are paths.
    pub materials: Named<Material<String>>,
    #[serde(borrow)]
    pub prefabs: Named<Fields<'a>>,
    #[serde(borrow)]
    pub entities: Vec<Fields<'a>>,
    /// Belongs to the game.
    #[serde(borrow, deserialize_with = "part")]
    pub state: Option<&'a str>,
}

fn part<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<&'de str>, D::Error> {
    Ok(Some(<&RawValue>::deserialize(deserializer)?.get_ron()))
}

impl Default for SceneFile<'_> {
    fn default() -> Self {
        Self {
            materials: Named(Vec::new()),
            prefabs: Named(Vec::new()),
            entities: Vec::new(),
            state: None,
        }
    }
}

/// A map in which each name must be different.
pub struct Named<T>(pub Vec<(String, T)>);

/// The components of an entity by name: `(transform: (…), light: (…))`. Their values
/// are parts of the file's text.
pub struct Fields<'a>(pub Vec<(String, &'a str)>);

impl<'a> Fields<'a> {
    pub fn get(&self, name: &str) -> Option<&'a str> {
        let (_, value) = self.0.iter().find(|(known, _)| known == name)?;
        Some(value)
    }
}

/// What is wrong with a file, and where.
#[derive(Debug, PartialEq)]
pub struct Problem {
    pub at: Position,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Position { line, col } = self.at;
        write!(f, "line {line}, column {col}: {}", self.message)
    }
}

impl From<SpannedError> for Problem {
    fn from(error: SpannedError) -> Self {
        Self {
            at: error.span.start,
            message: error.code.to_string(),
        }
    }
}

impl Problem {
    /// A problem with a `part` of `file`, which must be a slice of it.
    pub fn new(file: &str, part: &str, message: String) -> Self {
        let offset = part.as_ptr() as usize - file.as_ptr() as usize;
        let before = &file[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        Self {
            at: Position {
                line: before.matches('\n').count() + 1,
                col: before[line_start..].chars().count() + 1,
            },
            message,
        }
    }
}

fn options() -> Options {
    // So that values look the way they do in Rust, but without `Some` and the names
    // of wrapper types.
    Options::default()
        .with_default_extension(Extensions::IMPLICIT_SOME | Extensions::UNWRAP_NEWTYPES)
}

pub fn parse(file: &str) -> Result<SceneFile<'_>, Problem> {
    Ok(options().from_str(file)?)
}

/// Reads a `part` of `file`, which must be a slice of it.
pub fn parse_part<'a, T: Deserialize<'a>>(file: &str, part: &'a str) -> Result<T, Problem> {
    options().from_str(part).map_err(|error| {
        let inner = Problem::from(error);
        let mut problem = Problem::new(file, part, inner.message);
        if inner.at.line == 1 {
            problem.at.col += inner.at.col - 1;
        } else {
            problem.at.line += inner.at.line - 1;
            problem.at.col = inner.at.col;
        }
        problem
    })
}

/// Writes a value on a single line. Equal values give equal text.
pub fn to_text(value: &impl Serialize) -> Result<String, ron::Error> {
    options().to_string_pretty(value, PrettyConfig::new().depth_limit(0))
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NamedVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for NamedVisitor<T> {
            type Value = Named<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("names and values in braces")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries: Vec<(String, T)> = Vec::new();
                while let Some(name) = map.next_key::<String>()? {
                    check_unused(&entries, &name)?;
                    entries.push((name, map.next_value()?));
                }
                Ok(Named(entries))
            }
        }

        deserializer.deserialize_map(NamedVisitor(PhantomData))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldsVisitor;

        impl<'de> Visitor<'de> for FieldsVisitor {
            type Value = Fields<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("components in parentheses")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = Vec::new();
                while let Some(name) = map.next_key_seed(FieldName)? {
                    check_unused(&fields, &name)?;
                    fields.push((name, map.next_value::<&RawValue>()?.get_ron()));
                }
                Ok(Fields(fields))
            }
        }

        // To the parser this is a struct, whose fields are checked later.
        deserializer.deserialize_struct("", &[], FieldsVisitor)
    }
}

fn check_unused<T, E: serde::de::Error>(entries: &[(String, T)], name: &str) -> Result<(), E> {
    if entries.iter().any(|(known, _)| known == name) {
        return Err(E::custom(format!("`{name}` occurs twice")));
    }
    Ok(())
}

struct FieldName;

impl<'de> DeserializeSeed<'de> for FieldName {
    type Value = String;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}

impl Visitor<'_> for FieldName {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the name of a component")
    }

    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<String, E> {
        Ok(name.to_owned())
    }
}

/// The parts of a scene file, already converted to text.
#[derive(Default)]
pub struct SceneText {
    pub materials: Vec<(String, String)>,
    pub prefabs: Vec<(String, EntityText)>,
    pub entities: Vec<EntityText>,
    pub state: Option<String>,
}

#[derive(Default)]
pub struct EntityText {
    pub components: Vec<(String, String)>,
    pub children: Vec<EntityText>,
}

impl fmt::Display for SceneText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "(")?;
        writeln!(f, "    materials: {{")?;
        for (name, material) in &self.materials {
            writeln!(f, "        {}: {material},", quoted(name))?;
        }
        writeln!(f, "    }},")?;
        writeln!(f, "    prefabs: {{")?;
        for (name, prefab) in &self.prefabs {
            write!(f, "        {}: ", quoted(name))?;
            prefab.write(f, 2)?;
        }
        writeln!(f, "    }},")?;
        writeln!(f, "    entities: [")?;
        for entity in &self.entities {
            write!(f, "        ")?;
            entity.write(f, 2)?;
        }
        writeln!(f, "    ],")?;
        if let Some(state) = &self.state {
            writeln!(f, "    state: {state},")?;
        }
        writeln!(f, ")")
    }
}

impl fmt::Display for EntityText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, 0)
    }
}

impl EntityText {
    /// The first line is already indented.
    fn write(&self, f: &mut fmt::Formatter<'_>, level: usize) -> fmt::Result {
        let indent = "    ".repeat(level);
        writeln!(f, "(")?;
        for (name, value) in &self.components {
            writeln!(f, "{indent}    {name}: {value},")?;
        }
        if !self.children.is_empty() {
            writeln!(f, "{indent}    children: [")?;
            for child in &self.children {
                write!(f, "{indent}        ")?;
                child.write(f, level + 2)?;
            }
            writeln!(f, "{indent}    ],")?;
        }
        writeln!(f, "{indent}),")
    }
}

pub fn quoted(text: &str) -> String {
    to_text(&text).unwrap_or_default()
}
