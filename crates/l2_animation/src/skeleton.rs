use glam::{Affine3A, Mat4, Quat, Vec3};

use crate::Clip;

/// Where a bone is, relative to its parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for BonePose {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl BonePose {
    pub fn matrix(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Blends from `self` (at 0) to `other` (at 1).
    pub fn blend(&self, other: &Self, amount: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, amount),
            rotation: self.rotation.slerp(other.rotation, amount),
            scale: self.scale.lerp(other.scale, amount),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub name: String,
    /// The index of the bone that this one is attached to.
    pub parent: Option<usize>,
    /// The pose while nothing moves it.
    pub rest: BonePose,
}

/// Bones and how they are connected.
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    bones: Vec<Bone>,
}

impl Skeleton {
    /// # Panics
    ///
    /// If a bone comes before its parent.
    pub fn new(bones: Vec<Bone>) -> Self {
        let mut ordered = bones.iter().enumerate();
        let ordered = ordered.all(|(i, bone)| bone.parent.is_none_or(|parent| parent < i));
        assert!(ordered, "parents must come before their children");
        Self { bones }
    }

    /// Parents come before their children.
    pub fn bones(&self) -> &[Bone] {
        &self.bones
    }

    /// The index of the first bone with this name.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|bone| bone.name == name)
    }

    pub fn rest_pose(&self) -> Pose {
        Pose(self.bones.iter().map(|bone| bone.rest).collect())
    }
}

/// The poses of all bones of a skeleton, in the same order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose(pub Vec<BonePose>);

impl Pose {
    /// Blends from `self` (at 0) to `other` (at 1).
    pub fn blend(&self, other: &Self, amount: f32) -> Self {
        let bones = self.0.iter().zip(&other.0);
        Self(bones.map(|(a, b)| a.blend(b, amount)).collect())
    }
}

/// How the surface of a mesh follows the bones.
#[derive(Clone, Debug, Default)]
pub struct Skin {
    /// The bones that the vertices refer to, as indices into the skeleton.
    pub bones: Vec<usize>,
    /// For each of `bones`, what takes the mesh to where the bone is the origin.
    pub inverse_bind: Vec<Affine3A>,
}

impl Skin {
    /// What moves the vertices along with each of the skin's bones. `bones` comes from
    /// [`Rig::place`].
    pub fn matrices(&self, bones: &[Affine3A]) -> Vec<Mat4> {
        let pairs = self.bones.iter().zip(&self.inverse_bind);
        pairs
            .map(|(bone, inverse_bind)| Mat4::from(bones[*bone] * *inverse_bind))
            .collect()
    }
}

/// Everything that moves in a model.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub skeleton: Skeleton,
    /// Moves, turns or scales the model as a whole.
    pub root: Affine3A,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
}

impl Rig {
    pub fn clip(&self, name: &str) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.name() == name)
    }

    /// Where the bones of a pose are in the model.
    pub fn place(&self, pose: &Pose) -> Vec<Affine3A> {
        let mut placed: Vec<Affine3A> = Vec::with_capacity(pose.0.len());
        for (bone, pose) in self.skeleton.bones.iter().zip(&pose.0) {
            let parent = bone.parent.map_or(self.root, |parent| placed[parent]);
            placed.push(parent * pose.matrix());
        }
        placed
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use super::*;

    fn bone(name: &str, parent: Option<usize>, translation: Vec3) -> Bone {
        Bone {
            name: name.into(),
            parent,
            rest: BonePose {
                translation,
                ..Default::default()
            },
        }
    }

    fn arm() -> Rig {
        let bones = vec![
            bone("shoulder", None, Vec3::Y),
            bone("elbow", Some(0), Vec3::X),
            bone("hand", Some(1), Vec3::X),
        ];
        Rig {
            skeleton: Skeleton::new(bones),
            ..Default::default()
        }
    }

    #[test]
    fn bones_carry_what_is_attached_to_them() {
        let mut rig = arm();
        let mut pose = rig.skeleton.rest_pose();
        let hand = rig.skeleton.find("hand").unwrap();
        let place = |rig: &Rig, pose: &Pose| Vec3::from(rig.place(pose)[hand].translation);
        assert_eq!(place(&rig, &pose), Vec3::new(2.0, 1.0, 0.0));

        pose.0[1].rotation = Quat::from_rotation_z(FRAC_PI_2);
        assert!(place(&rig, &pose).abs_diff_eq(Vec3::new(1.0, 2.0, 0.0), 1e-6));
        rig.root = Affine3A::from_scale(Vec3::splat(2.0));
        assert!(place(&rig, &pose).abs_diff_eq(Vec3::new(2.0, 4.0, 0.0), 1e-6));
    }

    #[test]
    fn skins_do_not_move_in_the_pose_they_were_made_in() {
        let rig = arm();
        let mut pose = rig.skeleton.rest_pose();
        let placed = rig.place(&pose);
        let skin = Skin {
            bones: vec![2, 0],
            inverse_bind: vec![placed[2].inverse(), placed[0].inverse()],
        };
        for matrix in skin.matrices(&placed) {
            assert!(matrix.abs_diff_eq(Mat4::IDENTITY, 1e-6));
        }
        pose.0[1].translation += Vec3::Z;
        let [hand, shoulder] = skin.matrices(&rig.place(&pose))[..] else {
            panic!("wrong number of matrices");
        };
        assert_eq!(hand.transform_point3(Vec3::ONE), Vec3::new(1.0, 1.0, 2.0));
        assert_eq!(shoulder.transform_point3(Vec3::ONE), Vec3::ONE);
    }

    #[test]
    fn blending_turns_the_short_way() {
        let turned = |angle| BonePose {
            rotation: Quat::from_rotation_y(angle),
            ..Default::default()
        };
        // The same rotation as -1, written as its opposite.
        let mut other = turned(-1.0);
        other.rotation = -other.rotation;
        let middle = turned(1.0).blend(&other, 0.5);
        assert!(middle.rotation.dot(Quat::IDENTITY).abs() > 0.999_99);
    }
}
