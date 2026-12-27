use super::*;
use crate::okf::{OkfLifecycle, OkfObjectKind};
use crate::osm_edge::{
    export_entries_to_osm_bundle, export_entries_with_annotations_to_osm_bundle,
};

#[test]
fn osm_edge_bridge_negative_witnesses_cover_reserved_ids_and_missing_binary()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    assert!(OsmEdgeConfig::new("").is_err());
    let store = LibraryStore::open(tmp.path().join("lib"))?;
    let below_user_floor = OSM_EDGE_DEFAULT_PARTITION - 1;
    assert!(export_store_to_osm_bundle(&store, &tmp.path().join("out"), below_user_floor).is_err());

    let bad_cfg = OsmEdgeConfig {
        binary_path: tmp.path().join("no-such-genesis-osm-bin"),
        store_path: tmp.path().join("store"),
        partition_id: OSM_EDGE_DEFAULT_PARTITION,
    };
    assert!(bad_cfg.clone().with_partition(below_user_floor).is_err());
    assert!(
        OsmEdgeBridge::new(OsmEdgeConfig {
            partition_id: below_user_floor,
            ..bad_cfg.clone()
        })
        .is_err()
    );

    let bridge = OsmEdgeBridge::new(bad_cfg)?;
    assert_eq!(bridge.config().partition_id, OSM_EDGE_DEFAULT_PARTITION);
    assert!(bridge.run_cmd(&["status"]).is_err());
    assert!(matches!(
        bridge.run_cmd_capture(&["status"]),
        Err(LibraryError::Storage { .. })
    ));
    assert!(bridge.run_cmd_allow_failure(&["status"]).is_err());
    assert!(bridge.doctor(None).is_err());
    assert!(bridge.search("", 10).is_err());
    assert!(bridge.sparql("   ").is_err());
    assert!(bridge.read_object(below_user_floor).is_err());
    assert!(bridge.read_object(OSM_EDGE_DEFAULT_PARTITION).is_err());
    assert!(bridge.list_objects().is_err());
    assert!(bridge.status().is_err());
    assert!(bridge.init_store().is_err());
    assert!(
        bridge
            .bundle_load_catalog(&store, &tmp.path().join("stg"))
            .is_err()
    );

    let attrs = OkfObjectAttributes {
        kind: OkfObjectKind::Receipt,
        lifecycle: OkfLifecycle::Active,
        bundle_id: Some("b1".to_string()),
        concept_id: None,
        doc_type: None,
        path: None,
        profile: None,
        content_hash: None,
    };
    assert!(
        bridge
            .create_okf_object(&attrs, &tmp.path().join("missing.md"))
            .is_err()
    );
    assert!(matches!(
        export_entries_to_osm_bundle(&[], &tmp.path().join("bad-part"), below_user_floor),
        Err(LibraryError::InvalidInput { .. })
    ));
    assert!(matches!(
        export_entries_with_annotations_to_osm_bundle(
            &[],
            &[],
            &tmp.path().join("bad-part-ann"),
            below_user_floor
        ),
        Err(LibraryError::InvalidInput { .. })
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let write_mock = |name: &str, body: &str| -> Result<PathBuf, std::io::Error> {
            let p = tmp.path().join(name);
            std::fs::write(&p, body)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
            Ok(p)
        };
        let mock_exists = write_mock(
            "mock-osm-exists.sh",
            "#!/bin/sh\nif [ \"$3\" = \"init\" ]; then echo ok; exit 0; fi\necho 'error: partition 0x10000 already exists' >&2\nexit 1\n",
        )?;
        let exists_bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: mock_exists,
            store_path: tmp.path().join("osm-exists"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION + 1,
        })?;
        assert!(exists_bridge.init_store()?.contains("already exists"));

        let mock_fail = write_mock(
            "mock-osm-fail.sh",
            "#!/bin/sh\nif [ \"$3\" = \"init\" ]; then echo ok; exit 0; fi\necho 'error: permission denied' >&2\nexit 2\n",
        )?;
        let fail_bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: mock_fail,
            store_path: tmp.path().join("osm-fail"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION + 1,
        })?;
        assert!(matches!(
            fail_bridge.init_store(),
            Err(LibraryError::Storage { .. })
        ));

        let mock_pipe = write_mock(
            "mock-osm-pipe.sh",
            "#!/bin/sh\nprintf 'piped-ok'\ncat >/dev/null\n",
        )?;
        let non_exec = tmp.path().join("not-executable-osm");
        std::fs::write(&non_exec, "#!/bin/sh\nexit 0\n")?;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644))?;
        assert!(!is_executable_file(&non_exec));
        assert!(is_executable_file(&mock_pipe));
        let pipe_bridge = OsmEdgeBridge::new(OsmEdgeConfig {
            binary_path: mock_pipe,
            store_path: tmp.path().join("osm-pipe"),
            partition_id: OSM_EDGE_DEFAULT_PARTITION + 1,
        })?;
        let large_stdin = vec![b'a'; 200_000];
        assert_eq!(
            pipe_bridge.run_cmd_with_stdin(&["ingest"], &large_stdin)?,
            "piped-ok"
        );
        assert!(matches!(
            fail_bridge.run_cmd_with_stdin(&["ingest"], &large_stdin),
            Err(LibraryError::Storage { .. })
        ));
    }
    Ok(())
}
