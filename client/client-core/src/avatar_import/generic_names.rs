//! Strict generic glTF bone-name heuristic mapper (Unity / Mixamo / Blender / VRM conventions · s-1149).

use super::humanoid::HumanoidBone;

/// Strictly match a generic glTF node name (e.g. Unity / Mixamo / Blender Rigify) to a
/// [`HumanoidBone`].
///
/// Strips common namespace prefixes (e.g. `mixamorig:`) and normalizes ASCII case / separators
/// (`_`, `-`, `.`, space) before exact lookup. Returns `None` on ambiguous or unrecognized names.
pub fn match_generic_humanoid_bone_name(raw_name: &str) -> Option<HumanoidBone> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }

    let after_colon = trimmed.rsplit(':').next().unwrap_or(trimmed);
    let normalized = normalize_bone_key(after_colon);

    match normalized.as_str() {
        // Torso
        "hips" | "pelvis" | "jbipchips" => Some(HumanoidBone::Hips),
        "spine" | "spine0" | "spine1" | "jbipcspine" => Some(HumanoidBone::Spine),
        "chest" | "spine2" | "jbipcchest" => Some(HumanoidBone::Chest),
        "upperchest" | "spine3" | "jbipcupperchest" => Some(HumanoidBone::UpperChest),
        "neck" | "jbipcneck" => Some(HumanoidBone::Neck),

        // Head
        "head" | "jbipchead" => Some(HumanoidBone::Head),
        "lefteye" | "eyel" | "leyes" | "jadjleye" => Some(HumanoidBone::LeftEye),
        "righteye" | "eyer" | "reyes" | "jadjreye" => Some(HumanoidBone::RightEye),
        "jaw" => Some(HumanoidBone::Jaw),

        // Left Leg
        "leftupperleg" | "leftupleg" | "upperlegl" | "thighl" | "leftthigh" | "jbiplupperleg" => {
            Some(HumanoidBone::LeftUpperLeg)
        }
        "leftlowerleg" | "leftleg" | "lowerlegl" | "calfl" | "shinl" | "leftshin"
        | "jbipllowerleg" => Some(HumanoidBone::LeftLowerLeg),
        "leftfoot" | "footl" | "jbiplfoot" => Some(HumanoidBone::LeftFoot),
        "lefttoes" | "lefttoebase" | "toel" | "toesl" | "jbipltoebase" => {
            Some(HumanoidBone::LeftToes)
        }

        // Right Leg
        "rightupperleg" | "rightupleg" | "upperlegr" | "thighr" | "rightthigh"
        | "jbiprupperleg" => Some(HumanoidBone::RightUpperLeg),
        "rightlowerleg" | "rightleg" | "lowerlegr" | "calfr" | "shinr" | "rightshin"
        | "jbiprlowerleg" => Some(HumanoidBone::RightLowerLeg),
        "rightfoot" | "footr" | "jbiprfoot" => Some(HumanoidBone::RightFoot),
        "righttoes" | "righttoebase" | "toer" | "toesr" | "jbiprtoebase" => {
            Some(HumanoidBone::RightToes)
        }

        // Left Arm
        "leftshoulder" | "shoulderl" | "claviclel" | "leftclavicle" | "jbiplshoulder" => {
            Some(HumanoidBone::LeftShoulder)
        }
        "leftupperarm" | "leftarm" | "upperarml" | "jbiplupperarm" => {
            Some(HumanoidBone::LeftUpperArm)
        }
        "leftlowerarm" | "leftforearm" | "lowerarml" | "forearml" | "jbipllowerarm" => {
            Some(HumanoidBone::LeftLowerArm)
        }
        "lefthand" | "handl" | "jbiplhand" => Some(HumanoidBone::LeftHand),

        // Right Arm
        "rightshoulder" | "shoulderr" | "clavicler" | "rightclavicle" | "jbiprshoulder" => {
            Some(HumanoidBone::RightShoulder)
        }
        "rightupperarm" | "rightarm" | "upperarmr" | "jbiprupperarm" => {
            Some(HumanoidBone::RightUpperArm)
        }
        "rightlowerarm" | "rightforearm" | "lowerarmr" | "forearmr" | "jbiprlowerarm" => {
            Some(HumanoidBone::RightLowerArm)
        }
        "righthand" | "handr" | "jbiprhand" => Some(HumanoidBone::RightHand),

        // Left Fingers
        "leftthumbmetacarpal" | "lefthandthumb1" | "jbiplthumb1" => {
            Some(HumanoidBone::LeftThumbMetacarpal)
        }
        "leftthumbproximal" | "lefthandthumb2" | "jbiplthumb2" => {
            Some(HumanoidBone::LeftThumbProximal)
        }
        "leftthumbdistal" | "lefthandthumb3" | "jbiplthumb3" => Some(HumanoidBone::LeftThumbDistal),
        "leftindexproximal" | "lefthandindex1" | "jbiplindex1" => {
            Some(HumanoidBone::LeftIndexProximal)
        }
        "leftindexintermediate" | "lefthandindex2" | "jbiplindex2" => {
            Some(HumanoidBone::LeftIndexIntermediate)
        }
        "leftindexdistal" | "lefthandindex3" | "jbiplindex3" => Some(HumanoidBone::LeftIndexDistal),
        "leftmiddleproximal" | "lefthandmiddle1" | "jbiplmiddle1" => {
            Some(HumanoidBone::LeftMiddleProximal)
        }
        "leftmiddleintermediate" | "lefthandmiddle2" | "jbiplmiddle2" => {
            Some(HumanoidBone::LeftMiddleIntermediate)
        }
        "leftmiddledistal" | "lefthandmiddle3" | "jbiplmiddle3" => {
            Some(HumanoidBone::LeftMiddleDistal)
        }
        "leftringproximal" | "lefthandring1" | "jbiplring1" => Some(HumanoidBone::LeftRingProximal),
        "leftringintermediate" | "lefthandring2" | "jbiplring2" => {
            Some(HumanoidBone::LeftRingIntermediate)
        }
        "leftringdistal" | "lefthandring3" | "jbiplring3" => Some(HumanoidBone::LeftRingDistal),
        "leftlittleproximal" | "lefthandpinky1" | "jbipllittle1" => {
            Some(HumanoidBone::LeftLittleProximal)
        }
        "leftlittleintermediate" | "lefthandpinky2" | "jbipllittle2" => {
            Some(HumanoidBone::LeftLittleIntermediate)
        }
        "leftlittledistal" | "lefthandpinky3" | "jbipllittle3" => {
            Some(HumanoidBone::LeftLittleDistal)
        }

        // Right Fingers
        "rightthumbmetacarpal" | "righthandthumb1" | "jbiprthumb1" => {
            Some(HumanoidBone::RightThumbMetacarpal)
        }
        "rightthumbproximal" | "righthandthumb2" | "jbiprthumb2" => {
            Some(HumanoidBone::RightThumbProximal)
        }
        "rightthumbdistal" | "righthandthumb3" | "jbiprthumb3" => {
            Some(HumanoidBone::RightThumbDistal)
        }
        "rightindexproximal" | "righthandindex1" | "jbiprindex1" => {
            Some(HumanoidBone::RightIndexProximal)
        }
        "rightindexintermediate" | "righthandindex2" | "jbiprindex2" => {
            Some(HumanoidBone::RightIndexIntermediate)
        }
        "rightindexdistal" | "righthandindex3" | "jbiprindex3" => {
            Some(HumanoidBone::RightIndexDistal)
        }
        "rightmiddleproximal" | "righthandmiddle1" | "jbiprmiddle1" => {
            Some(HumanoidBone::RightMiddleProximal)
        }
        "rightmiddleintermediate" | "righthandmiddle2" | "jbiprmiddle2" => {
            Some(HumanoidBone::RightMiddleIntermediate)
        }
        "rightmiddledistal" | "righthandmiddle3" | "jbiprmiddle3" => {
            Some(HumanoidBone::RightMiddleDistal)
        }
        "rightringproximal" | "righthandring1" | "jbiprring1" => {
            Some(HumanoidBone::RightRingProximal)
        }
        "rightringintermediate" | "righthandring2" | "jbiprring2" => {
            Some(HumanoidBone::RightRingIntermediate)
        }
        "rightringdistal" | "righthandring3" | "jbiprring3" => Some(HumanoidBone::RightRingDistal),
        "rightlittleproximal" | "righthandpinky1" | "jbiprlittle1" => {
            Some(HumanoidBone::RightLittleProximal)
        }
        "rightlittleintermediate" | "righthandpinky2" | "jbiprlittle2" => {
            Some(HumanoidBone::RightLittleIntermediate)
        }
        "rightlittledistal" | "righthandpinky3" | "jbiprlittle3" => {
            Some(HumanoidBone::RightLittleDistal)
        }

        _ => None,
    }
}

fn normalize_bone_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}
