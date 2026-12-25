use serde_json::{Value, json};

use super::ToolDefinition;
use super::schema::{color_schema, main_tool, main_tool_with_defs, vec3_schema};

fn animation_curve_key_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "time": { "type": "number" },
            "value": { "type": "number" },
            "inTangent": { "type": "number" },
            "outTangent": { "type": "number" }
        },
        "required": ["time", "value"],
        "additionalProperties": false
    })
}

fn min_max_curve_def_schema() -> Value {
    json!({
        "description": "ParticleSystem.MinMaxCurve: constant number, [min, max] pair, keyframe array, or object with mode ('Constant' | 'TwoConstants' | 'Curve' | 'TwoCurves').",
        "anyOf": [
            { "type": "number" },
            { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
            { "type": "array", "items": { "$ref": "#/$defs/AnimCurveKey" }, "minItems": 1 },
            {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["Constant", "Curve", "TwoCurves", "TwoConstants"] },
                    "constant": { "type": "number" },
                    "constantMin": { "type": "number" },
                    "constantMax": { "type": "number" },
                    "min": { "type": "number" },
                    "max": { "type": "number" },
                    "value": { "type": "number" },
                    "curveMultiplier": { "type": "number" },
                    "multiplier": { "type": "number" },
                    "curve": { "$ref": "#/$defs/AnimCurve" },
                    "curveMin": { "$ref": "#/$defs/AnimCurve" },
                    "curveMax": { "$ref": "#/$defs/AnimCurve" },
                    "keys": { "type": "array", "items": { "$ref": "#/$defs/AnimCurveKey" }, "minItems": 1 }
                },
                "additionalProperties": false
            }
        ]
    })
}

fn gradient_def_schema() -> Value {
    json!({
        "type": "object",
        "description": "Unity Gradient with up to 8 colorKeys and 8 alphaKeys.",
        "properties": {
            "mode": { "type": "string", "enum": ["Blend", "Fixed", "PerceptualBlend"] },
            "colorKeys": {
                "type": "array",
                "minItems": 1,
                "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "color": { "$ref": "#/$defs/Color" },
                        "time": { "type": "number", "minimum": 0, "maximum": 1 }
                    },
                    "required": ["color"],
                    "additionalProperties": false
                }
            },
            "alphaKeys": {
                "type": "array",
                "minItems": 1,
                "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "alpha": { "type": "number", "minimum": 0, "maximum": 1 },
                        "time": { "type": "number", "minimum": 0, "maximum": 1 }
                    },
                    "required": ["alpha"],
                    "additionalProperties": false
                }
            }
        },
        "additionalProperties": false
    })
}

fn min_max_gradient_def_schema() -> Value {
    json!({
        "description": "ParticleSystem.MinMaxGradient: Color, Gradient ({colorKeys, alphaKeys?}), or object with mode ('Color' | 'Gradient' | 'TwoColors' | 'TwoGradients' | 'RandomColor').",
        "anyOf": [
            { "$ref": "#/$defs/Color" },
            { "$ref": "#/$defs/Gradient" },
            {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["Color", "Gradient", "TwoColors", "TwoGradients", "RandomColor"] },
                    "color": { "$ref": "#/$defs/Color" },
                    "colorMin": { "$ref": "#/$defs/Color" },
                    "colorMax": { "$ref": "#/$defs/Color" },
                    "gradient": { "$ref": "#/$defs/Gradient" },
                    "gradientMin": { "$ref": "#/$defs/Gradient" },
                    "gradientMax": { "$ref": "#/$defs/Gradient" }
                },
                "additionalProperties": false
            }
        ]
    })
}

fn particle_system_defs() -> Value {
    json!({
        "Vec3": vec3_schema(),
        "Color": color_schema(),
        "AnimCurveKey": animation_curve_key_schema(),
        "AnimCurve": {
            "description": "AnimationCurve as keyframe array [{time, value, inTangent?, outTangent?}] or {keys: [...], preWrapMode?, postWrapMode?}.",
            "anyOf": [
                { "type": "array", "items": { "$ref": "#/$defs/AnimCurveKey" }, "minItems": 1 },
                {
                    "type": "object",
                    "properties": {
                        "keys": { "type": "array", "items": { "$ref": "#/$defs/AnimCurveKey" }, "minItems": 1 },
                        "preWrapMode": { "type": "string" },
                        "postWrapMode": { "type": "string" }
                    },
                    "required": ["keys"],
                    "additionalProperties": false
                }
            ]
        },
        "MinMaxCurve": min_max_curve_def_schema(),
        "Gradient": gradient_def_schema(),
        "MinMaxGradient": min_max_gradient_def_schema()
    })
}

pub(super) fn particle_system_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 15: ParticleSystem Authoring & Edit-Mode Preview ──────────────────────────
        main_tool(
            "particle_system_get",
            "Inspects a ParticleSystem's state, main, emission (rate & bursts), shape, colorOverLifetime, sizeOverLifetime, and ParticleSystemRenderer settings.",
            json!({
                "id": { "type": "string", "description": "GameObject, ParticleSystem, or ParticleSystemRenderer handle." }
            }),
            &["id"],
        ),
        main_tool_with_defs(
            "particle_system_set",
            "Configures ParticleSystem modules (main, emission, shape, colorOverLifetime, sizeOverLifetime, renderer) with Undo support and standard Unity scene YAML persistence.",
            json!({
                "id": { "type": "string", "description": "GameObject, ParticleSystem, or ParticleSystemRenderer handle." },
                "main": {
                    "type": "object",
                    "description": "Main module settings.",
                    "properties": {
                        "duration": { "type": "number", "exclusiveMinimum": 0 },
                        "loop": { "type": "boolean" },
                        "prewarm": { "type": "boolean" },
                        "startDelay": { "$ref": "#/$defs/MinMaxCurve" },
                        "startLifetime": { "$ref": "#/$defs/MinMaxCurve" },
                        "startSpeed": { "$ref": "#/$defs/MinMaxCurve" },
                        "startSize3D": { "type": "boolean" },
                        "startSize": { "$ref": "#/$defs/MinMaxCurve" },
                        "startSizeX": { "$ref": "#/$defs/MinMaxCurve" },
                        "startSizeY": { "$ref": "#/$defs/MinMaxCurve" },
                        "startSizeZ": { "$ref": "#/$defs/MinMaxCurve" },
                        "startColor": { "$ref": "#/$defs/MinMaxGradient" },
                        "gravityModifier": { "$ref": "#/$defs/MinMaxCurve" },
                        "maxParticles": { "type": "integer", "minimum": 0 },
                        "simulationSpace": { "type": "string", "enum": ["Local", "World", "Custom"] },
                        "simulationSpeed": { "type": "number", "minimum": 0 },
                        "scalingMode": { "type": "string", "enum": ["Hierarchy", "Local", "Shape"] },
                        "playOnAwake": { "type": "boolean" },
                        "stopAction": { "type": "string", "enum": ["None", "Disable", "Destroy", "Callback"] }
                    },
                    "additionalProperties": false
                },
                "emission": {
                    "type": "object",
                    "description": "Emission module settings.",
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "rateOverTime": { "$ref": "#/$defs/MinMaxCurve" },
                        "rateOverDistance": { "$ref": "#/$defs/MinMaxCurve" },
                        "bursts": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "time": { "type": "number", "minimum": 0, "default": 0 },
                                    "count": { "$ref": "#/$defs/MinMaxCurve" },
                                    "minCount": { "type": "integer", "minimum": 0 },
                                    "maxCount": { "type": "integer", "minimum": 0 },
                                    "cycleCount": { "type": "integer", "minimum": 0, "default": 1, "description": "0 = infinite cycles." },
                                    "repeatInterval": { "type": "number", "minimum": 0, "default": 0.01 },
                                    "probability": { "type": "number", "minimum": 0, "maximum": 1, "default": 1 }
                                },
                                "additionalProperties": false
                            }
                        }
                    },
                    "additionalProperties": false
                },
                "shape": {
                    "type": "object",
                    "description": "Shape module settings.",
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "shapeType": { "type": "string", "description": "ParticleSystemShapeType enum name (e.g. Sphere, Hemisphere, Cone, ConeVolume, Box, BoxShell, BoxEdge, Circle, Donut, Rectangle, SingleSidedEdge, Mesh)." },
                        "radius": { "type": "number", "minimum": 0 },
                        "radiusThickness": { "type": "number", "minimum": 0, "maximum": 1 },
                        "angle": { "type": "number", "minimum": 0, "maximum": 90 },
                        "length": { "type": "number", "minimum": 0 },
                        "arc": { "type": "number" },
                        "donutRadius": { "type": "number" },
                        "boxThickness": { "$ref": "#/$defs/Vec3" },
                        "position": { "$ref": "#/$defs/Vec3" },
                        "rotation": { "$ref": "#/$defs/Vec3" },
                        "scale": { "$ref": "#/$defs/Vec3" },
                        "alignToDirection": { "type": "boolean" },
                        "randomDirectionAmount": { "type": "number" },
                        "sphericalDirectionAmount": { "type": "number" },
                        "randomPositionAmount": { "type": "number" }
                    },
                    "additionalProperties": false
                },
                "colorOverLifetime": {
                    "type": "object",
                    "description": "Color over Lifetime module settings.",
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "gradient": { "$ref": "#/$defs/MinMaxGradient" },
                        "color": { "$ref": "#/$defs/MinMaxGradient" }
                    },
                    "additionalProperties": false
                },
                "sizeOverLifetime": {
                    "type": "object",
                    "description": "Size over Lifetime module settings.",
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "separateAxes": { "type": "boolean" },
                        "curve": { "$ref": "#/$defs/MinMaxCurve" },
                        "size": { "$ref": "#/$defs/MinMaxCurve" },
                        "x": { "$ref": "#/$defs/MinMaxCurve" },
                        "y": { "$ref": "#/$defs/MinMaxCurve" },
                        "z": { "$ref": "#/$defs/MinMaxCurve" }
                    },
                    "additionalProperties": false
                },
                "renderer": {
                    "type": "object",
                    "description": "ParticleSystemRenderer settings.",
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "renderMode": { "type": "string", "enum": ["Billboard", "Stretch", "HorizontalBillboard", "VerticalBillboard", "Mesh", "None"] },
                        "material": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "Material asset path ('Assets/...mat'), built-in name ('Default-ParticleSystem.mat', 'Default-Particle.mat'), or null." },
                        "trailMaterial": { "oneOf": [{ "type": "string" }, { "type": "null" }] },
                        "sortingOrder": { "type": "integer" },
                        "sortingLayerName": { "type": "string" },
                        "sortMode": { "type": "string", "enum": ["None", "Distance", "OldestInFront", "YoungestInFront", "Depth"] },
                        "alignment": { "type": "string", "enum": ["View", "World", "Local", "Facing", "Velocity"] },
                        "minParticleSize": { "type": "number", "minimum": 0 },
                        "maxParticleSize": { "type": "number", "minimum": 0 },
                        "lengthScale": { "type": "number" },
                        "velocityScale": { "type": "number" },
                        "mesh": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "Mesh asset path, primitive name ('Cube', 'Sphere', 'Quad', ...), or null." }
                    },
                    "additionalProperties": false
                },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
            particle_system_defs(),
        ),
        main_tool(
            "particle_system_preview",
            "Steps/simulates a ParticleSystem in Edit mode (Simulate(time, withChildren, restart)) so VFX appearance can be inspected via screenshot without entering Play mode, or clears preview particles when clear=true.",
            json!({
                "id": { "type": "string", "description": "GameObject, ParticleSystem, or ParticleSystemRenderer handle." },
                "time": { "type": "number", "minimum": 0, "default": 0.5, "description": "Simulation time in seconds." },
                "withChildren": { "type": "boolean", "default": true, "description": "Also simulate child ParticleSystems." },
                "restart": { "type": "boolean", "default": true, "description": "Restart from t=0 before stepping to 'time'." },
                "fixedTimeStep": { "type": "boolean", "default": true },
                "clear": { "type": "boolean", "default": false, "description": "If true, stop and clear preview particles instead of simulating." }
            }),
            &["id"],
        ),
    ]
}

pub(super) fn audio_tools() -> Vec<ToolDefinition> {
    vec![
        // ── Section 19: Audio Authoring & Inspection ──────────────────────────────────────────
        main_tool(
            "audio_source_get",
            "Inspects an AudioSource component (clip with length/frequency/channels metadata, volume, pitch, loop, playOnAwake, mute, spatialBlend, minDistance, maxDistance, rolloffMode, dopplerLevel, priority).",
            json!({
                "id": { "type": "string", "description": "GameObject or AudioSource component handle." }
            }),
            &["id"],
        ),
        main_tool(
            "audio_source_set",
            "Atomically configures an AudioSource component with Undo/Redo and standard Unity scene YAML persistence.",
            json!({
                "id": { "type": "string", "description": "GameObject or AudioSource component handle." },
                "clip": { "oneOf": [{ "type": "string" }, { "type": "null" }], "description": "AudioClip asset path, 32-char GUID, or null to clear." },
                "volume": { "type": "number", "minimum": 0, "maximum": 1 },
                "pitch": { "type": "number", "minimum": -3, "maximum": 3 },
                "loop": { "type": "boolean" },
                "playOnAwake": { "type": "boolean" },
                "mute": { "type": "boolean" },
                "spatialBlend": { "type": "number", "minimum": 0, "maximum": 1 },
                "minDistance": { "type": "number", "minimum": 0 },
                "maxDistance": { "type": "number", "exclusiveMinimum": 0 },
                "rolloffMode": { "oneOf": [{ "type": "string", "enum": ["Logarithmic", "Linear", "Custom"] }, { "type": "integer", "minimum": 0, "maximum": 2 }] },
                "dopplerLevel": { "type": "number", "minimum": 0, "maximum": 5 },
                "priority": { "type": "integer", "minimum": 0, "maximum": 256 },
                "panStereo": { "type": "number", "minimum": -1, "maximum": 1 },
                "bypassEffects": { "type": "boolean" },
                "bypassListenerEffects": { "type": "boolean" },
                "bypassReverbZones": { "type": "boolean" },
                "enabled": { "type": "boolean" },
                "undoGroupName": { "type": "string" }
            }),
            &["id"],
        ),
        main_tool(
            "audio_import_get",
            "Reads AudioImporter settings (forceToMono, loadInBackground, ambisonic, defaultSampleSettings) from an audio asset's .meta.",
            json!({
                "path": { "type": "string", "description": "Project-relative audio asset path under Assets/." }
            }),
            &["path"],
        ),
        main_tool(
            "audio_import_set",
            "Updates AudioImporter .meta settings (forceToMono, loadInBackground, ambisonic, loadType, compressionFormat, quality, sampleRateSetting, sampleRateOverride, preloadAudioData) in Unity 6000.0.71f1 .meta YAML format.",
            json!({
                "path": { "type": "string", "description": "Project-relative audio asset path under Assets/." },
                "forceToMono": { "type": "boolean" },
                "loadInBackground": { "type": "boolean" },
                "ambisonic": { "type": "boolean" },
                "loadType": { "type": "string", "enum": ["DecompressOnLoad", "CompressedInMemory", "Streaming"] },
                "compressionFormat": { "type": "string", "enum": ["PCM", "Vorbis", "ADPCM", "MP3", "VAG", "HEVAG", "XMA", "AAC", "GCADPCM", "ATRAC9"] },
                "quality": { "type": "number", "minimum": 0, "maximum": 1 },
                "sampleRateSetting": { "type": "string", "enum": ["PreserveSampleRate", "OptimizeSampleRate", "OverrideSampleRate"] },
                "sampleRateOverride": { "type": "integer", "minimum": 1 },
                "preloadAudioData": { "type": "boolean" },
                "conversionMode": { "type": "integer", "minimum": 0 },
                "defaultSampleSettings": {
                    "type": "object",
                    "properties": {
                        "loadType": { "type": "string", "enum": ["DecompressOnLoad", "CompressedInMemory", "Streaming"] },
                        "compressionFormat": { "type": "string", "enum": ["PCM", "Vorbis", "ADPCM", "MP3", "VAG", "HEVAG", "XMA", "AAC", "GCADPCM", "ATRAC9"] },
                        "quality": { "type": "number", "minimum": 0, "maximum": 1 },
                        "sampleRateSetting": { "type": "string", "enum": ["PreserveSampleRate", "OptimizeSampleRate", "OverrideSampleRate"] },
                        "sampleRateOverride": { "type": "integer", "minimum": 1 },
                        "preloadAudioData": { "type": "boolean" },
                        "conversionMode": { "type": "integer", "minimum": 0 }
                    },
                    "additionalProperties": false
                },
                "reimport": { "type": "boolean", "default": true }
            }),
            &["path"],
        ),
    ]
}
