use std::collections::BTreeMap;

use glam::Vec3;

/// Columns along each side of a [`Tile`].
pub(crate) const SIDE: i32 = 32;
const COLUMNS: usize = (SIDE * SIDE) as usize;

/// Where someone can stand.
pub trait Space {
    /// Adds the heights of all floors at a place where there is enough room for a person.
    /// They can have any order, but have to be farther apart than
    /// [`GridSettings::step_height`].
    fn floors(&mut self, x: f32, z: f32, floors: &mut Vec<f32>);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSettings {
    /// The width of a column in meters. Passages that are narrower can be missed.
    pub cell_size: f32,
    /// The most that the floor of the next column can be higher or lower.
    pub step_height: f32,
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            cell_size: 0.2,
            step_height: 0.35,
        }
    }
}

impl GridSettings {
    /// The width of a tile in meters.
    pub fn tile_size(&self) -> f32 {
        self.cell_size * SIDE as f32
    }

    /// The tile that a point is in.
    pub fn tile_at(&self, point: Vec3) -> TileId {
        let column = |v: f32| ((v / self.cell_size).floor() as i32).div_euclid(SIDE);
        TileId {
            x: column(point.x),
            z: column(point.z),
        }
    }

    /// All tiles that touch a box.
    pub fn tiles_between(&self, min: Vec3, max: Vec3) -> impl Iterator<Item = TileId> + use<> {
        let (min, max) = (self.tile_at(min), self.tile_at(max));
        (min.z..=max.z).flat_map(move |z| (min.x..=max.x).map(move |x| TileId { x, z }))
    }

    /// The smallest and largest X and Z of a tile. Y is 0.
    pub fn tile_bounds(&self, id: TileId) -> (Vec3, Vec3) {
        let min = Vec3::new(id.x as f32, 0.0, id.z as f32) * self.tile_size();
        (min, min + Vec3::new(1.0, 0.0, 1.0) * self.tile_size())
    }

    fn center(&self, cell: Cell) -> (f32, f32) {
        let center = |v: i32| (v as f32 + 0.5) * self.cell_size;
        (center(cell.x), center(cell.z))
    }
}

/// The place of a tile among the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileId {
    pub x: i32,
    pub z: i32,
}

/// The place of a column in the whole world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub x: i32,
    pub z: i32,
}

/// A square part of the grid that is built at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    id: TileId,
    /// Where the floors of each column begin, and in the end the number of all floors.
    first: Vec<u16>,
    floors: Vec<Floor>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Floor {
    height: f32,
    column: u16,
}

impl Tile {
    /// Asks for the floors of all columns. See [`TileBuilder`] for doing it bit by bit.
    pub fn build(id: TileId, settings: GridSettings, space: &mut impl Space) -> Self {
        let mut builder = TileBuilder::new(id, settings);
        loop {
            if let Some(tile) = builder.advance(COLUMNS, space) {
                return tile;
            }
        }
    }

    pub fn id(&self) -> TileId {
        self.id
    }

    fn column(&self, column: usize) -> std::ops::Range<usize> {
        self.first[column] as usize..self.first[column + 1] as usize
    }
}

/// A [`Tile`] that is not finished yet.
#[derive(Clone, Debug)]
pub struct TileBuilder {
    settings: GridSettings,
    tile: Tile,
    found: Vec<f32>,
}

impl TileBuilder {
    pub fn new(id: TileId, settings: GridSettings) -> Self {
        let mut first = Vec::with_capacity(COLUMNS + 1);
        first.push(0);
        let floors = Vec::with_capacity(COLUMNS);
        Self {
            settings,
            tile: Tile { id, first, floors },
            found: Vec::new(),
        }
    }

    pub fn id(&self) -> TileId {
        self.tile.id
    }

    /// Asks for the floors of some more columns. Returns the tile after the last one. Do not
    /// use the builder again then.
    pub fn advance(&mut self, columns: usize, space: &mut impl Space) -> Option<Tile> {
        let tile = &mut self.tile;
        for _ in 0..columns {
            let column = tile.first.len() - 1;
            if column == COLUMNS {
                break;
            }
            let cell = Cell {
                x: tile.id.x * SIDE + column as i32 % SIDE,
                z: tile.id.z * SIDE + column as i32 / SIDE,
            };
            let (x, z) = self.settings.center(cell);
            self.found.clear();
            space.floors(x, z, &mut self.found);
            // Nobody needs that many, and the numbers have to fit.
            self.found.truncate(63);
            self.found.sort_by(f32::total_cmp);
            tile.floors.extend(self.found.iter().map(|height| Floor {
                height: *height,
                column: column as u16,
            }));
            tile.first.push(tile.floors.len() as u16);
        }
        let done = tile.first.len() == COLUMNS + 1;
        done.then(|| Tile {
            id: tile.id,
            first: std::mem::take(&mut tile.first),
            floors: std::mem::take(&mut tile.floors),
        })
    }
}

/// One floor of one column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spot {
    /// An index into [`Grid::tiles`].
    pub tile: u32,
    pub floor: u32,
}

/// All places where people can walk. See the [crate](crate) for an example.
#[derive(Clone, Debug, Default)]
pub struct Grid {
    settings: GridSettings,
    /// Indices into `tiles`.
    ids: BTreeMap<TileId, u32>,
    tiles: Vec<Tile>,
}

impl Grid {
    pub fn new(settings: GridSettings) -> Self {
        Self {
            settings,
            ids: BTreeMap::new(),
            tiles: Vec::new(),
        }
    }

    pub fn settings(&self) -> GridSettings {
        self.settings
    }

    /// Adds a tile, or replaces the old one.
    pub fn insert(&mut self, tile: Tile) {
        match self.ids.get(&tile.id) {
            Some(index) => self.tiles[*index as usize] = tile,
            None => {
                self.ids.insert(tile.id, self.tiles.len() as u32);
                self.tiles.push(tile);
            }
        }
    }

    pub fn contains(&self, id: TileId) -> bool {
        self.ids.contains_key(&id)
    }

    pub fn tiles(&self) -> impl Iterator<Item = TileId> {
        self.ids.keys().copied()
    }

    /// The closest place to stand, if there is one within a distance. `point` is where the
    /// feet are.
    pub fn nearest(&self, point: Vec3, max_distance: f32) -> Option<Vec3> {
        let spot = self.nearest_spot(point, max_distance)?;
        Some(self.position(spot))
    }

    /// All places to stand near a point, for example to draw them.
    pub fn places(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Vec3> {
        let around = Vec3::new(radius, 0.0, radius);
        let ids = self
            .settings
            .tiles_between(center - around, center + around);
        let tiles = ids.filter_map(|id| self.ids.get(&id));
        let spots = tiles.flat_map(|tile| {
            let floors = self.tiles[*tile as usize].floors.len() as u32;
            (0..floors).map(|floor| Spot { tile: *tile, floor })
        });
        let places = spots.map(|spot| self.position(spot));
        places.filter(move |place| place.distance_squared(center) < radius * radius)
    }

    pub(crate) fn nearest_spot(&self, point: Vec3, max_distance: f32) -> Option<Spot> {
        let center = self.cell_at(point);
        let mut best: Option<(f32, Spot)> = None;
        for ring in 0.. {
            // Nothing in this ring can be closer than this.
            let closest = (ring - 1).max(0) as f32 * self.settings.cell_size;
            let limit = best.map_or(max_distance, |(distance, _)| distance);
            if closest > limit {
                break;
            }
            for cell in around(center, ring) {
                for spot in self.column(cell) {
                    let distance = self.position(spot).distance(point);
                    // Half a column is only due to the grid.
                    let limit = best.map_or(max_distance + 0.71 * self.settings.cell_size, |b| b.0);
                    if distance < limit {
                        best = Some((distance, spot));
                    }
                }
            }
        }
        best.map(|(_, spot)| spot)
    }

    pub(crate) fn tile_sizes(&self) -> impl Iterator<Item = usize> {
        self.tiles.iter().map(|tile| tile.floors.len())
    }

    pub(crate) fn cell_at(&self, point: Vec3) -> Cell {
        let cell = |v: f32| (v / self.settings.cell_size).floor() as i32;
        Cell {
            x: cell(point.x),
            z: cell(point.z),
        }
    }

    pub(crate) fn cell(&self, spot: Spot) -> Cell {
        let tile = &self.tiles[spot.tile as usize];
        let column = i32::from(tile.floors[spot.floor as usize].column);
        Cell {
            x: tile.id.x * SIDE + column % SIDE,
            z: tile.id.z * SIDE + column / SIDE,
        }
    }

    pub(crate) fn position(&self, spot: Spot) -> Vec3 {
        let (x, z) = self.settings.center(self.cell(spot));
        Vec3::new(x, self.height(spot), z)
    }

    fn height(&self, spot: Spot) -> f32 {
        self.tiles[spot.tile as usize].floors[spot.floor as usize].height
    }

    /// All floors of a column.
    fn column(&self, cell: Cell) -> impl Iterator<Item = Spot> + use<> {
        let id = TileId {
            x: cell.x.div_euclid(SIDE),
            z: cell.z.div_euclid(SIDE),
        };
        let column = cell.z.rem_euclid(SIDE) * SIDE + cell.x.rem_euclid(SIDE);
        let tile = self.ids.get(&id).copied();
        let floors = tile.map(|tile| self.tiles[tile as usize].column(column as usize));
        let tile = tile.unwrap_or_default();
        floors.into_iter().flatten().map(move |floor| Spot {
            tile,
            floor: floor as u32,
        })
    }

    /// Where someone gets who walks from a floor to a column next to it.
    pub(crate) fn step(&self, from: Spot, to: Cell) -> Option<Spot> {
        let height = self.height(from);
        let difference = |spot: &Spot| (self.height(*spot) - height).abs();
        let floors = self.column(to);
        let nearest = floors.min_by(|a, b| difference(a).total_cmp(&difference(b)));
        nearest.filter(|spot| difference(spot) <= self.settings.step_height)
    }
}

/// The columns at a certain distance, as a square.
fn around(center: Cell, ring: i32) -> impl Iterator<Item = Cell> {
    (-ring..=ring).flat_map(move |z| {
        // Only the first and last row are full.
        let every = if z.abs() == ring {
            1
        } else {
            (2 * ring).max(1)
        };
        (-ring..=ring).step_by(every as usize).map(move |x| Cell {
            x: center.x + x,
            z: center.z + z,
        })
    })
}
