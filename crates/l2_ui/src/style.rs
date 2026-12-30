use glam::{Vec2, Vec3, Vec4};

/// Converts a color such as `0xff8800`, as used by image editors and websites.
pub fn srgb(color: u32) -> Vec4 {
    let channel = |shift: u32| {
        let value = (color >> shift & 0xff) as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    Vec3::new(channel(16), channel(8), channel(0)).extend(1.0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    /// As large as the contents, or whatever else the layout asks for.
    #[default]
    Auto,
    Points(f32),
    /// A part of the parent's size, where 1 is all of it.
    Fraction(f32),
}

impl From<f32> for Length {
    fn from(points: f32) -> Self {
        Self::Points(points)
    }
}

/// Distances from the four sides of an element.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Edges {
    pub const fn all(distance: f32) -> Self {
        Self::symmetric(distance, distance)
    }

    pub const fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self {
            left: horizontal,
            top: vertical,
            right: horizontal,
            bottom: vertical,
        }
    }
}

/// The direction in which an element lines up its children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    Row,
    #[default]
    Column,
}

/// Where children go across the [`Axis`], or lines of text in their element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    /// Children become as large as their parent. Text stays at the start.
    Stretch,
}

/// Where children go along the [`Axis`] if there is space left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// Places in a parent for [`Style::anchor`]. Any others between 0 and 1 work too.
pub struct Anchor;

impl Anchor {
    pub const TOP_LEFT: Vec2 = Vec2::new(0.0, 0.0);
    pub const TOP: Vec2 = Vec2::new(0.5, 0.0);
    pub const TOP_RIGHT: Vec2 = Vec2::new(1.0, 0.0);
    pub const LEFT: Vec2 = Vec2::new(0.0, 0.5);
    pub const CENTER: Vec2 = Vec2::new(0.5, 0.5);
    pub const RIGHT: Vec2 = Vec2::new(1.0, 0.5);
    pub const BOTTOM_LEFT: Vec2 = Vec2::new(0.0, 1.0);
    pub const BOTTOM: Vec2 = Vec2::new(0.5, 1.0);
    pub const BOTTOM_RIGHT: Vec2 = Vec2::new(1.0, 1.0);
}

/// The size, place and look of an element. By default it is invisible, as large
/// as its children, and lines them up from top to bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub max_width: Length,
    /// Share of the space left in the parent that this element fills.
    pub grow: f32,
    /// Places the element on top of its parent instead of next to its siblings:
    /// 0 is the left or top end, 1 the right or bottom. The margin still applies.
    pub anchor: Option<Vec2>,
    /// Space around the element.
    pub margin: Edges,
    /// Space between the element's sides and its children.
    pub padding: Edges,

    pub axis: Axis,
    pub align: Align,
    pub justify: Justify,
    /// Continue in another row or column when there is no space left.
    pub wrap: bool,
    /// Space between children.
    pub gap: f32,

    /// The last component is opacity, so the default is invisible.
    pub background: Vec4,
    pub border_color: Vec4,
    /// The border covers the outermost part of the element and moves nothing.
    pub border_width: f32,
    pub corner_radius: f32,

    /// Clicks on this element do not reach the game behind it. This always holds
    /// for interactive elements.
    pub blocks_clicks: bool,
}

impl Style {
    /// Lines up children from left to right, centered vertically.
    pub fn row(gap: f32) -> Self {
        Self {
            axis: Axis::Row,
            align: Align::Center,
            gap,
            ..Default::default()
        }
    }

    /// Lines up children from top to bottom.
    pub fn column(gap: f32) -> Self {
        Self {
            gap,
            ..Default::default()
        }
    }
}

/// A font family that was added to an [`Interface`](crate::Interface). The default
/// is Open Sans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Font(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font: Font,
    /// Height of the font in points.
    pub size: f32,
    /// 400 is regular and 600 semibold. The closest one in the family is used.
    pub weight: u16,
    pub color: Vec4,
    pub align: Align,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: Font::default(),
            size: 16.0,
            weight: 400,
            color: Vec4::ONE,
            align: Align::Start,
        }
    }
}

/// The look of the built-in widgets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub text: TextStyle,
    /// For boxes around other elements. The widgets do not use this themselves.
    pub panel: Style,
    /// For buttons and the like, depending on what the pointer does.
    pub idle: Vec4,
    pub hovered: Vec4,
    pub held: Vec4,
    /// Shows what is on or filled.
    pub accent: Vec4,
    /// Surrounds the element selected with the keyboard.
    pub focus: Vec4,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            text: TextStyle::default(),
            panel: Style {
                padding: Edges::all(16.0),
                gap: 10.0,
                background: srgb(0x12161d).truncate().extend(0.92),
                corner_radius: 10.0,
                blocks_clicks: true,
                ..Default::default()
            },
            idle: srgb(0x475366),
            hovered: srgb(0x5d6c84),
            held: srgb(0x364050),
            accent: srgb(0xf2a33c),
            focus: srgb(0xffffff),
        }
    }
}
