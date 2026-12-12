use super::*;

fn v(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3 { x, y, z }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn logarithmic_rolloff_is_inverse_distance_clamped_at_max() {
    assert_eq!(attenuation(LOGARITHMIC, 0.5, 1.0, 500.0, 1.0, None), 1.0);
    assert!(close(
        attenuation(LOGARITHMIC, 2.0, 1.0, 500.0, 1.0, None),
        0.5
    ));
    assert!(close(
        attenuation(LOGARITHMIC, 11.0, 1.0, 500.0, 1.0, None),
        1.0 / 11.0
    ));
    // Rolloff scale 2 halves faster.
    assert!(close(
        attenuation(LOGARITHMIC, 2.0, 1.0, 500.0, 2.0, None),
        1.0 / 3.0
    ));
    // Past max distance the level stays.
    let at_max = attenuation(LOGARITHMIC, 10.0, 1.0, 10.0, 1.0, None);
    assert!(close(
        attenuation(LOGARITHMIC, 50.0, 1.0, 10.0, 1.0, None),
        at_max
    ));
}

#[test]
fn linear_rolloff_reaches_zero_at_max() {
    assert_eq!(attenuation(LINEAR, 1.0, 1.0, 11.0, 1.0, None), 1.0);
    assert!(close(attenuation(LINEAR, 6.0, 1.0, 11.0, 1.0, None), 0.5));
    assert_eq!(attenuation(LINEAR, 11.0, 1.0, 11.0, 1.0, None), 0.0);
    assert_eq!(attenuation(LINEAR, 20.0, 1.0, 11.0, 1.0, None), 0.0);
}

#[test]
fn custom_rolloff_samples_the_curve_over_max_distance() {
    let curve = [1.0, 0.5, 0.0];
    assert!(close(
        attenuation(CUSTOM, 0.0, 1.0, 10.0, 1.0, Some(&curve)),
        1.0
    ));
    assert!(close(
        attenuation(CUSTOM, 5.0, 1.0, 10.0, 1.0, Some(&curve)),
        0.5
    ));
    assert!(close(
        attenuation(CUSTOM, 7.5, 1.0, 10.0, 1.0, Some(&curve)),
        0.25
    ));
    assert!(close(
        attenuation(CUSTOM, 30.0, 1.0, 10.0, 1.0, Some(&curve)),
        0.0
    ));
}

fn source(position: Vector3, blend: f32) -> SourceSpatial<'static> {
    SourceSpatial {
        position,
        velocity: Vector3::default(),
        doppler_listener_position: None,
        pan_stereo: 0.0,
        spatial_blend: blend,
        spread: 0.0,
        doppler_level: 1.0,
        min_distance: 1.0,
        max_distance: 500.0,
        rolloff_mode: LOGARITHMIC,
        rolloff_curve: None,
        spatial_blend_curve: None,
        spread_curve: None,
    }
}

#[test]
fn measured_doppler_pose_is_independent_of_panning_and_handles_coincidence() {
    let mut s = source(v(6.0, 0.0, 8.0), 1.0);
    s.velocity = v(0.0, 0.0, -20.0);
    let listener = Listener::default();
    let before = spatialize_measured(&s, &listener, 1.0, 1.0);
    s.doppler_listener_position = Some(v(0.0, 0.0, 1.0));
    let after = spatialize_measured(&s, &listener, 1.0, 1.0);
    assert!(close(
        after.matrix[0] / after.matrix[3],
        before.matrix[0] / before.matrix[3]
    ));
    assert!(close(after.audibility, 1.0 / 85.0_f32.sqrt()));
    assert_ne!(after.audibility, before.audibility);
    assert_ne!(after.pitch, before.pitch);
    s.doppler_listener_position = Some(s.position);
    assert_eq!(spatialize_measured(&s, &listener, 1.0, 1.0).pitch, 1.0);
}

#[test]
fn two_d_ignores_distance_and_pans_by_balance() {
    let mut s = source(v(100.0, 0.0, 0.0), 0.0);
    let out = spatialize(&s, &Listener::default(), 1.0, 1.0);
    assert_eq!(out.matrix, [1.0, 0.0, 0.0, 1.0]);
    s.pan_stereo = 0.5;
    let out = spatialize(&s, &Listener::default(), 1.0, 1.0);
    assert_eq!(out.matrix, [0.5, 0.0, 0.0, 1.0]);
}

#[test]
fn three_d_pans_to_the_side_the_source_is_on() {
    // Unity is left-handed: +x is to the right of a listener looking down +z.
    let right = spatialize(
        &source(v(2.0, 0.0, 0.0), 1.0),
        &Listener::default(),
        1.0,
        1.0,
    );
    let left_gain = right.matrix[0] + right.matrix[1];
    let right_gain = right.matrix[2] + right.matrix[3];
    assert!(close(right_gain, 0.5), "{right:?}");
    assert!(close(left_gain, 0.0));
    let ahead = spatialize(
        &source(v(0.0, 0.0, 2.0), 1.0),
        &Listener::default(),
        1.0,
        1.0,
    );
    assert!(close(ahead.matrix[0] + ahead.matrix[1], 0.5));
    assert!(close(ahead.matrix[2] + ahead.matrix[3], 0.5));
    // Spread 180: no direction any more.
    let mut wide = source(v(2.0, 0.0, 0.0), 1.0);
    wide.spread = 180.0;
    let wide = spatialize(&wide, &Listener::default(), 1.0, 1.0);
    assert!(close(wide.matrix[0] + wide.matrix[1], 0.5));
}

#[test]
fn spatial_blend_mixes_2d_and_3d() {
    let out = spatialize(
        &source(v(0.0, 0.0, 3.0), 0.5),
        &Listener::default(),
        1.0,
        1.0,
    );
    // 0.5 * 1 (2D) + 0.5 * (1/3) (3D at 3 m).
    assert!(
        close(out.matrix[0] + out.matrix[1], 0.5 + 0.5 / 3.0),
        "{out:?}"
    );
}

#[test]
fn doppler_raises_the_pitch_of_an_approaching_source() {
    let mut s = source(v(0.0, 0.0, 10.0), 1.0);
    s.velocity = v(0.0, 0.0, -34.0);
    let out = spatialize(&s, &Listener::default(), 1.0, 1.0);
    assert!(close(out.pitch, 340.0 / 306.0), "{}", out.pitch);
    s.doppler_level = 0.0;
    assert_eq!(spatialize(&s, &Listener::default(), 1.0, 1.0).pitch, 1.0);
    // A listener moving towards the source.
    let listener = Listener {
        velocity: v(0.0, 0.0, 34.0),
        ..Listener::default()
    };
    let still = source(v(0.0, 0.0, 10.0), 1.0);
    assert!(close(
        spatialize(&still, &listener, 1.0, 1.0).pitch,
        374.0 / 340.0
    ));
}

#[test]
fn measured_stereo_matrix_preserves_channel_energy_and_mono_level() {
    let mut s = source(v(3.0, 0.0, 4.0), 1.0);
    s.rolloff_mode = LINEAR;
    s.max_distance = 20.0;
    let listener = Listener::default();
    let output = spatialize_measured(&s, &listener, 1.0, 1.0);
    assert_eq!(
        output.matrix,
        [0.2686677, 0.2686677, 0.74235195, 0.74235195]
    );
    assert_eq!(
        output.mono_matrix.unwrap(),
        [0.2686677, 0.0, 0.0, 0.74235195]
    );
    s.spread = 180.0;
    let output = spatialize_measured(&s, &listener, 1.0, 1.0);
    assert_eq!(
        output.matrix,
        [0.7761278, 0.14454883, 0.14454883, 0.7761278]
    );
    assert_eq!(
        output.mono_matrix.unwrap(),
        [0.46033832, 0.0, 0.0, 0.46033832]
    );
    // The same relative pose with a translated and rotated listener.
    let turned = Listener {
        position: v(7.0, 8.0, 9.0),
        forward: v(1.0, 0.0, 0.0),
        ..listener
    };
    s.position = v(11.0, 8.0, 6.0);
    assert_eq!(spatialize_measured(&s, &turned, 1.0, 1.0), output);
}

#[test]
fn measured_logarithmic_gain_continues_past_max_distance() {
    let mut s = source(v(0.0, 0.0, 100.0), 1.0);
    s.max_distance = 20.0;
    let output = spatialize_measured(&s, &Listener::default(), 1.0, 1.0);
    assert_eq!(output.mono_matrix.unwrap()[0], 0.0070710676);
    assert!(output.audibility < spatialize(&s, &Listener::default(), 1.0, 1.0).audibility);
    s.spatial_blend = 0.5;
    s.position = v(3.0, 0.0, 4.0);
    s.rolloff_mode = LINEAR;
    let output = spatialize_measured(&s, &Listener::default(), 1.0, 1.0);
    assert_eq!(
        output.matrix,
        [0.5996135, 0.15224504, 0.42066613, 0.86803454]
    );
    assert_eq!(
        output.mono_matrix.unwrap(),
        [0.4685823, 0.0, 0.0, 0.7370034]
    );
}

#[test]
fn measured_doppler_uses_relative_radial_velocity_and_both_scale_factors() {
    let mut s = source(v(0.0, 0.0, 20.0), 1.0);
    s.velocity.z = -20.0;
    let mut listener = Listener::default();
    assert_eq!(
        spatialize_measured(&s, &listener, 1.0, 1.0).pitch,
        1.0 + 20.0 / 340.0
    );
    listener.velocity.z = 20.0;
    assert_eq!(
        spatialize_measured(&s, &listener, 1.0, 1.0).pitch,
        1.0 + 40.0 / 340.0
    );
    s.doppler_level = 2.0;
    assert_eq!(spatialize_measured(&s, &listener, 1.0, 0.0).pitch, 1.0);
    assert_eq!(
        spatialize_measured(&s, &listener, 1.0, 2.0).pitch,
        1.0 + 160.0 / 340.0
    );
    s.velocity = v(20.0, 0.0, 0.0);
    listener.velocity = Vector3::default();
    assert_eq!(spatialize_measured(&s, &listener, 1.0, 1.0).pitch, 1.0);
}

#[test]
fn tables_interpolate() {
    assert_eq!(sample_table(&[0.0, 1.0], 0.25), 0.25);
    assert_eq!(sample_table(&[0.0, 1.0], 2.0), 1.0);
    assert_eq!(sample_table(&[3.0], 0.7), 3.0);
}

/// A source off the listener's position, without spread.
fn towards(blend: f32, volume: f32) -> Panning {
    Panning {
        direction: Some((0.6, 0.8)),
        spread: 0.0,
        blend,
        volume,
    }
}

#[test]
fn mono_output_gains_blend_speaker_levels_before_the_downmix() {
    // 2D: stereo clips at 0.707 times their pan gains, mono clips at full level.
    let flat = MonoGains::new(-0.5, &Panning::FLAT, true);
    assert_eq!(flat.stereo, [STEREO_TO_MONO, STEREO_TO_MONO * 0.5]);
    assert_eq!(flat.mono, 1.0);
    // Full 3D: unity per channel, so only the attenuation remains.
    let full = MonoGains::new(0.5, &towards(1.0, 0.25), true);
    assert_eq!(full.stereo, [0.25, 0.25]);
    assert_eq!(full.mono, 0.25);
    // Half blend, pan -0.5 (tests/projects/audiopitch `context_mono_3d_half`): the levels
    // (0.933, 0.25) mix down to 0.9659, times the blended attenuation.
    let gain = 1.0 / 5f32.sqrt();
    let volume = 0.5 + 0.5 * gain;
    let half = MonoGains::new(-0.5, &towards(0.5, volume), true);
    assert!(
        (half.mono - 0.965_925_8 * volume).abs() < 1e-6,
        "{}",
        half.mono
    );
    // Pan +0.5 is not the mirror image (`context_mono_3d_half_right`): (0.75, 0.433).
    let right = MonoGains::new(0.5, &towards(0.5, volume), true);
    assert!(
        (right.mono - 0.866_025_4 * volume).abs() < 1e-6,
        "{}",
        right.mono
    );
    // A stereo clip blends its 2D channel levels with unity (`context_mono_3d_stereo_half`).
    let [l, r] = half.stereo;
    assert!((l - 0.8535 * volume).abs() < 1e-6 && (r - 0.676_75 * volume).abs() < 1e-6);
}

/// Tests/projects/audiopitch SIX_SPATIAL.md: Mono output at the listener's position, and
/// mono clips with spread heard as two inputs, on the measured release only.
#[test]
fn measured_mono_clips_double_with_spread_and_the_listener_position_reaches_every_speaker() {
    let at_listener = |blend, spread| Panning {
        direction: None,
        spread,
        blend,
        volume: 1.0,
    };
    // Full 3D at the listener: sqrt(2) per stereo channel; a mono clip without spread takes
    // every speaker's sqrt(2) through the downmix, sqrt(7); with spread, sqrt(2).
    let full = MonoGains::new(0.0, &at_listener(1.0, 0.0), true);
    assert_eq!(full.stereo, [std::f32::consts::SQRT_2; 2]);
    assert!((full.mono - 7f32.sqrt()).abs() < 1e-6);
    let spread = MonoGains::new(0.0, &at_listener(1.0, 90.0), true);
    assert_eq!(spread.mono, std::f32::consts::SQRT_2);
    // Half blend, pan -0.5 (`_centre_monoclip_half`, `_centre_monoclip_spread_half`,
    // `_centre_stereoclip_half`).
    let half = MonoGains::new(-0.5, &at_listener(0.5, 0.0), true);
    assert!((half.mono - 1.722_188).abs() < 1e-5, "{half:?}");
    assert!((half.stereo[0] - 1.060_607).abs() < 1e-5 && (half.stereo[1] - 0.883_857).abs() < 1e-5);
    let half_spread = MonoGains::new(-0.5, &at_listener(0.5, 90.0), true);
    assert!(
        (half_spread.mono - 0.972_232).abs() < 1e-5,
        "{half_spread:?}"
    );
    // 2D with spread (`_flat_monoclip_spread`): half of each balance gain, averaged into
    // Mono, on the front pair of Stereo and 5.1 without LFE.
    let mut s = source(v(2.0, 0.0, 1.0), 0.0);
    s.pan_stereo = -0.5;
    s.spread = 90.0;
    let flat = spatialize_measured(&s, &Listener::default(), 1.0, 1.0);
    assert!((flat.mono_output.mono - 0.530_25).abs() < 1e-6);
    assert_eq!(flat.mono_matrix.unwrap(), [0.5, 0.0, 0.0, 0.25]);
    let five_one = SpeakerLayout::of(6).unwrap();
    let surround = spatialize_in(&s, &Listener::default(), 1.0, 1.0, true, Some(&five_one))
        .surround
        .unwrap();
    let mono: Vec<f32> = (0..6).map(|c| surround.mono[c * 2]).collect();
    assert_eq!(mono, [0.5, 0.25, 0.0, 0.0, 0.0, 0.0]);
    // Other releases keep the unmeasured mono clip and listener-position gains.
    let other = spatialize(&s, &Listener::default(), 1.0, 1.0);
    assert_eq!(other.mono_output.mono, 1.0);
    assert_eq!(MonoGains::new(0.0, &at_listener(1.0, 0.0), false).mono, 1.0);
}

#[test]
fn surround_gains_pan_between_neighbouring_speakers() {
    // Recorded per-channel gains at attenuation 0.5 (tests/projects/audiopitch).
    let direction = |x: f32, z: f32| {
        let length = (x * x + z * z).sqrt();
        Some((x / length, z / length))
    };
    let quad = SpeakerLayout::of(4).unwrap();
    let gains = surround(
        &quad,
        0.0,
        &Panning {
            direction: direction(1.97, -0.347),
            spread: 0.0,
            blend: 1.0,
            volume: 0.5,
        },
        false,
    );
    let mono: Vec<f32> = (0..4).map(|c| gains.mono[c * 2]).collect();
    for (got, want) in mono.iter().zip([0.0, 0.28681, 0.0, 0.40946]) {
        assert!((got - want).abs() < 2e-4, "{mono:?}");
    }
    let five_one = SpeakerLayout::of(6).unwrap();
    let gains = surround(
        &five_one,
        0.0,
        &Panning {
            direction: direction(1.0, 1.732),
            spread: 0.0,
            blend: 1.0,
            volume: 0.5,
        },
        false,
    );
    let mono: Vec<f32> = (0..6).map(|c| gains.mono[c * 2]).collect();
    for (got, want) in mono.iter().zip([0.0, 0.44405, 0.22984, 0.5, 0.0, 0.0]) {
        assert!((got - want).abs() < 2e-4, "{mono:?}");
    }
    // 2D: a mono clip on the front pair and on LFE at unity; a stereo clip on its own
    // front speaker only.
    let flat = surround(
        &five_one,
        0.0,
        &Panning {
            direction: None,
            spread: 0.0,
            blend: 0.0,
            volume: 1.0,
        },
        false,
    );
    assert_eq!(flat.mono[0], 0.5f32.sqrt());
    assert_eq!(flat.mono[3 * 2], 1.0);
    assert_eq!(&flat.stereo[..4], &[1.0, 0.0, 0.0, 1.0]);
    assert!(flat.stereo[4..].iter().all(|g| *g == 0.0));
    // At the listener every speaker gets sqrt(2) / count.
    let centre = surround(
        &quad,
        0.0,
        &Panning {
            direction: None,
            spread: 0.0,
            blend: 1.0,
            volume: 1.0,
        },
        false,
    );
    assert_eq!(centre.mono[0], std::f32::consts::SQRT_2 / 4.0);
    // Spread averages the two directions of a mono clip; LFE stays at unity.
    let spread = surround(
        &five_one,
        0.0,
        &Panning {
            direction: direction(1.97, -0.347),
            spread: 90.0,
            blend: 1.0,
            volume: 0.5,
        },
        false,
    );
    let mono: Vec<f32> = (0..6).map(|c| spread.mono[c * 2]).collect();
    for (got, want) in mono.iter().zip([0.0, 0.24617, 0.0, 0.5, 0.04336, 0.28953]) {
        assert!((got - want).abs() < 2e-4, "{mono:?}");
    }
}
