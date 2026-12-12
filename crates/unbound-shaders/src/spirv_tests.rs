use super::*;

fn minimal_header(bound: u32) -> Vec<u32> {
    vec![MAGIC, 0x0001_0000, 0, bound, 0]
}

#[test]
fn rejects_empty_and_short_headers() {
    for len in 0..HEADER_WORDS {
        let words = vec![MAGIC; len];
        let err = validate_header(&words).unwrap_err().to_string();
        assert!(err.contains("empty SPIR-V"), "len={len}: {err}");
        assert!(iter_instructions(&words).is_err());
        assert!(instructions(&words).is_err());
    }
}

#[test]
fn rejects_invalid_magic_and_nonzero_schema() {
    let mut bad_magic = minimal_header(1);
    bad_magic[0] = 0xdead_beef;
    assert!(
        validate_header(&bad_magic)
            .unwrap_err()
            .to_string()
            .contains("invalid magic")
    );

    let mut bad_schema = minimal_header(1);
    bad_schema[4] = 1;
    assert!(
        validate_header(&bad_schema)
            .unwrap_err()
            .to_string()
            .contains("schema")
    );
}

#[test]
fn rejects_word_count_zero_and_truncated_instructions() {
    let mut zero_count = minimal_header(2);
    zero_count.push(op::CAPABILITY); // word_count == 0
    assert!(instructions(&zero_count).is_err());

    let mut truncated = minimal_header(2);
    truncated.push(encode_header(4, op::DECORATE));
    truncated.push(1);
    truncated.push(decoration::LOCATION);
    // missing 4th word
    assert!(instructions(&truncated).is_err());

    // Zero-alloc iterator surfaces the same error and terminates cleanly.
    let mut iter = iter_instructions(&truncated).unwrap();
    assert!(iter.next().unwrap().is_err());
    assert!(iter.next().is_none());
}

#[test]
fn decodes_and_encodes_utf8_strings_across_word_boundaries() {
    let cases = [
        "",
        "a",
        "ab",
        "abc",
        "abcd",
        "main",
        "sampler_MainTex",
        "SPV_GOOGLE_hlsl_functionality1",
        "αβγδ_café",
    ];
    for &text in &cases {
        let mut encoded = Vec::new();
        encode_string_words(text, &mut encoded);
        assert_eq!(string_word_len(&encoded), Some(encoded.len()));
        assert_eq!(decode_string(&encoded), text);
    }

    // Trailing non-zero garbage after a NUL terminator must be ignored.
    let trailing = [u32::from_le_bytes(*b"hi\0X"), u32::from_le_bytes(*b"ZZZZ")];
    assert_eq!(string_word_len(&trailing), Some(1));
    assert_eq!(decode_string(&trailing), "hi");

    // Missing NUL terminator still decodes all available bytes lossily without panicking,
    // while string_word_len returns None.
    let unterminated = [u32::from_le_bytes(*b"abcd")];
    assert_eq!(string_word_len(&unterminated), None);
    assert_eq!(decode_string(&unterminated), "abcd");

    // Invalid UTF-8 bytes fall back to replacement characters without panicking.
    let invalid_utf8 = [u32::from_le_bytes([0xff, b'a', 0, 0])];
    assert_eq!(decode_string(&invalid_utf8), "\u{fffd}a");
}

#[test]
fn parses_names_decorations_semantics_extensions_and_entry_points() {
    let mut builder = ModuleBuilder::from_header(&minimal_header(10), 64).unwrap();
    let entry_fn = builder.fresh_id();
    let var_in = builder.fresh_id();
    let var_out = builder.fresh_id();
    let struct_ty = builder.fresh_id();

    // OpExtension "SPV_GOOGLE_hlsl_functionality1"
    let mut ext = vec![0];
    encode_string_words("SPV_GOOGLE_hlsl_functionality1", &mut ext);
    ext[0] = encode_header(ext.len(), op::EXTENSION);
    builder.push_raw(&ext);

    // OpEntryPoint Fragment %entry_fn "frag_main" %var_in %var_out
    let mut ep = vec![0, 4, entry_fn];
    encode_string_words("frag_main", &mut ep);
    ep.push(var_in);
    ep.push(var_out);
    ep[0] = encode_header(ep.len(), op::ENTRY_POINT);
    builder.push_raw(&ep);

    // OpName & OpMemberName
    builder.push_name(var_in, "in_uv");
    let mut mname = vec![0, struct_ty, 2];
    encode_string_words("_Color", &mut mname);
    mname[0] = encode_header(mname.len(), op::MEMBER_NAME);
    builder.push_raw(&mname);

    // OpDecorate, OpMemberDecorate, OpDecorateString (HlslSemanticGOOGLE)
    builder.push_decorate(var_in, decoration::LOCATION, &[3]);
    builder.push_member_decorate(struct_ty, 2, decoration::OFFSET, &[16]);
    let mut sem = vec![0, var_in, decoration::HLSL_SEMANTIC];
    encode_string_words("texcoord0", &mut sem);
    sem[0] = encode_header(sem.len(), op::DECORATE_STRING);
    builder.push_raw(&sem);

    let words = builder.finish();
    assert_eq!(words[BOUND_WORD], 14);

    let insts: Vec<Inst<'_>> = iter_instructions(&words)
        .unwrap()
        .collect::<Result<Vec<_>>>()
        .unwrap();
    assert_eq!(insts.len(), 7);

    assert_eq!(
        insts[0].as_extension().as_deref(),
        Some("SPV_GOOGLE_hlsl_functionality1")
    );
    assert_eq!(
        insts[1].as_entry_point(),
        Some(EntryPoint {
            execution_model: 4,
            function_id: entry_fn,
            name: "frag_main".to_string(),
            interface: &[var_in, var_out],
        })
    );
    assert_eq!(insts[2].as_name(), Some((var_in, "in_uv".to_string())));
    assert_eq!(
        insts[3].as_member_name(),
        Some((struct_ty, 2, "_Color".to_string()))
    );
    assert_eq!(
        insts[4].as_decorate(),
        Some((var_in, decoration::LOCATION, &[3u32][..]))
    );
    assert_eq!(
        insts[5].as_member_decorate(),
        Some((struct_ty, 2, decoration::OFFSET, &[16u32][..]))
    );
    assert_eq!(
        insts[6].as_hlsl_semantic(),
        Some((var_in, "TEXCOORD0".to_string()))
    );
}

#[test]
fn module_builder_patches_in_place_and_updates_bound() {
    let mut src = minimal_header(5);
    src.extend_from_slice(&[
        encode_header(4, op::TYPE_POINTER),
        2,
        storage_class::UNIFORM_CONSTANT,
        1,
    ]);
    src.extend_from_slice(&[encode_header(4, op::LOAD), 1, 4, 3]);

    let mut b = ModuleBuilder::from_header(&src, 16).unwrap();
    let new_ty = b.fresh_id();
    let new_ptr = b.fresh_id();
    assert_eq!((new_ty, new_ptr), (5, 6));

    for inst in iter_instructions(&src).unwrap() {
        let inst = inst.unwrap();
        match inst.op() {
            op::TYPE_POINTER => b.push_patched2(inst.slice(), 1, new_ptr, 3, new_ty),
            op::LOAD => b.push_patched(inst.slice(), 1, new_ty),
            _ => b.push_raw(inst.slice()),
        }
    }
    let out = b.finish();
    assert_eq!(out[BOUND_WORD], 7);
    let list = instructions(&out).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(
        &out[list[0].0..list[0].0 + list[0].1],
        &[encode_header(4, op::TYPE_POINTER), 6, 0, 5]
    );
    assert_eq!(
        &out[list[1].0..list[1].0 + list[1].1],
        &[encode_header(4, op::LOAD), 5, 4, 3]
    );
    assert_eq!(words_to_le_bytes(&out[..1]), MAGIC.to_le_bytes());
}
