use super::geometry::{
    Measure, mesh_face_geometry, node_geometry, part_ids, polyline_length, polyline_midpoint,
    resolve, value_text,
};
use super::*;
use plantwright_core::formats::step::import_step;

fn approx(a: DVec3, b: DVec3) -> bool {
    a.distance(b) < 1e-9
}

type BoxSpec = ([f64; 3], [f64; 3], [f64; 3]);

/// (寸法, 位置, 回転) の箱を並べたモデル
fn box_model(boxes: &[BoxSpec]) -> (Model, Vec<NodeId>, GeometryCache) {
    let mut model = Model::default();
    let ids: Vec<NodeId> = boxes
        .iter()
        .map(|&(size, position, rotation)| {
            let id = model.add_box(size, position);
            box_part(&mut model, id).rotation_deg = rotation;
            id
        })
        .collect();
    let mut cache = GeometryCache::default();
    cache.update(&model);
    (model, ids, cache)
}

fn box_part(model: &mut Model, id: NodeId) -> &mut BoxPart {
    match &mut model.get_mut(id).unwrap().kind {
        NodeKind::Box(part) => part,
        _ => unreachable!(),
    }
}

#[test]
fn anchor_round_trip_with_rotation() {
    let (model, ids, _) = box_model(&[([2.0, 1.0, 3.0], [1.0, 2.0, -1.0], [15.0, 30.0, 45.0])]);
    let world = DVec3::new(1.3, 2.2, -0.4);
    let anchor = Anchor::from_world(&model, ids[0], world).unwrap();
    assert!(approx(anchor.world(&model).unwrap(), world));
}

#[test]
fn anchor_follows_resize_and_move() {
    let (mut model, ids, _) = box_model(&[([2.0, 1.0, 1.0], [0.0; 3], [0.0; 3])]);
    let corner = Anchor::from_world(&model, ids[0], DVec3::new(1.0, 0.5, 0.5)).unwrap();
    assert!(approx(DVec3::from(corner.local), DVec3::ONE));
    let part = box_part(&mut model, ids[0]);
    part.size = [4.0, 2.0, 2.0];
    part.position = [10.0, 0.0, 0.0];
    assert!(approx(
        corner.world(&model).unwrap(),
        DVec3::new(12.0, 1.0, 1.0)
    ));
}

#[test]
fn box_vertices_are_unit_corners_in_anchor_frame() {
    // 回した箱の頂点が、アンカー座標系ではちょうど ±1 の角になる
    let (model, ids, cache) = box_model(&[([2.0, 1.0, 3.0], [1.0, 0.5, 0.0], [20.0, -35.0, 70.0])]);
    let geometry = cache.get(ids[0]).unwrap();
    assert_eq!(geometry.vertices.len(), 8);
    for &v in &geometry.vertices {
        let anchor = Anchor::from_world(&model, ids[0], v).unwrap();
        for c in anchor.local {
            assert!((c.abs() - 1.0).abs() < 1e-9, "{:?}", anchor.local);
        }
    }
}

#[test]
fn box_geometry_counts() {
    let (_, ids, cache) = box_model(&[([2.0, 1.0, 1.0], [0.0; 3], [0.0; 3])]);
    let g = cache.get(ids[0]).unwrap();
    assert_eq!((g.vertices.len(), g.edges.len(), g.faces.len()), (8, 12, 6));
    let mut lengths: Vec<f64> = g.edges.iter().map(|e| polyline_length(e)).collect();
    lengths.sort_by(f64::total_cmp);
    assert!((lengths[0] - 1.0).abs() < 1e-12);
    assert!((lengths[11] - 2.0).abs() < 1e-12);
}

fn find_face(cache: &GeometryCache, node: NodeId, pred: impl Fn(DVec3) -> bool) -> FaceRef {
    let faces = &cache.get(node).unwrap().faces;
    let face = faces.iter().position(|f| pred(f.center)).unwrap();
    FaceRef { node, face }
}

#[test]
fn distance_between_parallel_faces_of_two_boxes() {
    let (model, ids, cache) = box_model(&[
        ([1.0; 3], [0.0; 3], [0.0; 3]),
        ([1.0; 3], [3.0, 0.2, 0.0], [0.0; 3]),
    ]);
    // 1つ目の +X 面と 2つ目の -X 面のすき間は 3 - 0.5 - 0.5 = 2
    let a = find_face(&cache, ids[0], |c| c.x > 0.49);
    let b = find_face(&cache, ids[1], |c| c.x < 2.51);
    let kind = AnnotationKind::FaceDistance { a, b };
    let r = resolve(&kind, &model, &cache).unwrap();
    assert!(matches!(r.measure, Some(Measure::Length(d)) if (d - 2.0).abs() < 1e-12));
    let (start, end) = r.line.unwrap();
    assert!(approx(start, DVec3::new(0.5, 0.0, 0.0)));
    assert!(approx(end, DVec3::new(2.5, 0.0, 0.0)));
}

#[test]
fn angle_between_tilted_faces() {
    let (model, ids, cache) = box_model(&[
        ([1.0; 3], [0.0; 3], [0.0; 3]),
        ([1.0; 3], [3.0, 0.0, 0.0], [0.0, 0.0, 30.0]),
    ]);
    let top = find_face(&cache, ids[0], |c| c.y > 0.49);
    let faces = &cache.get(ids[1]).unwrap().faces;
    let highest = (0..faces.len())
        .max_by(|&x, &y| faces[x].center.y.total_cmp(&faces[y].center.y))
        .unwrap();
    let kind = AnnotationKind::FaceDistance {
        a: top,
        b: FaceRef {
            node: ids[1],
            face: highest,
        },
    };
    let r = resolve(&kind, &model, &cache).unwrap();
    assert!(matches!(r.measure, Some(Measure::Angle(d)) if (d - 30.0).abs() < 1e-9));
}

#[test]
fn box_face_order_matches_picking() {
    // ビューのピッキングの面番号は表示メッシュの面の並び。寸法側の面番号と同じ面を指すこと
    let part = BoxPart {
        size: [2.0, 1.0, 3.0],
        position: [0.5, 0.0, 0.0],
        rotation_deg: [0.0, 25.0, 0.0],
    };
    let geometry = node_geometry(&NodeKind::Box(part.clone())).unwrap();
    let (faces, _) = tessellate_breps(&[part.build_solid().unwrap()], 0.001);
    assert_eq!(faces.len(), 6);
    assert_eq!(faces.len(), geometry.faces.len());
    for (face, ours) in faces.iter().zip(&geometry.faces) {
        assert!(approx(mesh_face_geometry(face).center, ours.center));
        assert!(ours.planar);
    }
}

#[test]
fn imported_part_edges_and_faces() {
    let file = import_step(
        include_str!("../../../assets/sample_assembly.step"),
        "sample_assembly.step",
    )
    .unwrap();
    let mut model = Model::default();
    model.add_imported(
        file.root,
        file.unit,
        plantwright_core::model::StepSource::Sample,
    );
    let mut cache = GeometryCache::default();
    cache.update(&model);
    let parts = part_ids(&model);
    assert!(!parts.is_empty());
    for id in parts {
        let g = cache.get(id).unwrap();
        assert!(!g.faces.is_empty() && !g.edges.is_empty());
        assert!(g.edges.iter().all(|e| polyline_length(e) > 0.0));
        assert!(
            g.faces
                .iter()
                .all(|f| (f.normal.length() - 1.0).abs() < 1e-9)
        );
        // アンカーはワールドに戻すと同じ点になる
        let center = model.world_matrix(id).transform_point3(g.faces[0].center);
        let anchor = Anchor::from_world(&model, id, center).unwrap();
        assert!(approx(anchor.world(&model).unwrap(), center));
    }
}

#[test]
fn curved_edge_length_follows_curve() {
    let quarter: Vec<DVec3> = (0..=90)
        .map(|d| {
            let r = (d as f64).to_radians();
            DVec3::new(r.cos(), r.sin(), 0.0)
        })
        .collect();
    let length = polyline_length(&quarter);
    assert!((length - std::f64::consts::FRAC_PI_2).abs() < 1e-4);
    let mid = polyline_midpoint(&quarter);
    assert!(approx(mid, DVec3::new(0.5f64.sqrt(), 0.5f64.sqrt(), 0.0)));
}

#[test]
fn removed_part_hides_annotation_until_undo() {
    let (mut model, ids, cache) = box_model(&[([1.0; 3], [0.0; 3], [0.0; 3])]);
    let kind = AnnotationKind::EdgeLength {
        edge: EdgeRef {
            node: ids[0],
            edge: 0,
        },
    };
    let snapshot = model.snapshot(ids[0]).unwrap();
    model.remove(ids[0]);
    assert!(resolve(&kind, &model, &cache).is_none());
    // 部品の削除を元に戻すと同じ id で戻るので、寸法も見える
    model.restore(&snapshot);
    assert!(resolve(&kind, &model, &cache).is_some());
}

#[test]
fn records_round_trip_through_node_paths() {
    let file = import_step(
        include_str!("../../../assets/sample_assembly.step"),
        "sample_assembly.step",
    )
    .unwrap();
    let mut model = Model::default();
    model.add_imported(
        file.root,
        file.unit,
        plantwright_core::model::StepSource::Sample,
    );
    let box_id = model.add_box([10.0; 3], [300.0, 5.0, 0.0]);
    let deep = part_ids(&model)
        .into_iter()
        .find(|&id| model.ancestors(id).len() >= 3)
        .unwrap();
    let anchor = |node, local| Anchor { node, local };
    let mut annotations = Annotations::default();
    annotations.add(AnnotationKind::PointDistance {
        a: anchor(deep, [1.0, 2.0, 3.0]),
        b: anchor(box_id, [1.0, 1.0, -1.0]),
    });
    annotations.add(AnnotationKind::FaceDistance {
        a: FaceRef {
            node: deep,
            face: 1,
        },
        b: FaceRef {
            node: box_id,
            face: 2,
        },
    });
    annotations.add(AnnotationKind::EdgeLength {
        edge: EdgeRef {
            node: box_id,
            edge: 3,
        },
    });
    annotations.add(AnnotationKind::Note {
        at: anchor(deep, [0.0; 3]),
        text: "要確認".into(),
    });
    let records = to_records(&annotations, &model);
    assert_eq!(records.len(), 4);
    let json = serde_json::to_string(&records).unwrap();
    let parsed: Vec<AnnotationRecord> = serde_json::from_str(&json).unwrap();
    let (restored, skipped) = Annotations::from_records(&parsed, &model);
    assert_eq!(skipped, 0);
    let kinds = |a: &Annotations| a.items.iter().map(|a| a.kind.clone()).collect::<Vec<_>>();
    assert_eq!(kinds(&restored), kinds(&annotations));

    // 部品を消したら、その寸法は保存しない。読むときに見つからない部品は飛ばす
    model.remove(box_id);
    assert_eq!(to_records(&annotations, &model).len(), 1);
    let (restored, skipped) = Annotations::from_records(&parsed, &model);
    assert_eq!((restored.items.len(), skipped), (1, 3));
}

#[test]
fn undo_and_redo_annotation_changes() {
    let mut app = App::new();
    app.init_resource::<Annotations>()
        .init_resource::<History>()
        .init_resource::<Model>()
        .init_resource::<Selection>();
    let world = app.world_mut();
    let before = world.resource::<Annotations>().items.clone();
    let mut annotations = world.resource_mut::<Annotations>();
    annotations.add(AnnotationKind::EdgeLength {
        edge: EdgeRef { node: 1, edge: 0 },
    });
    let after = annotations.items.clone();
    record_change(
        &mut world.resource_mut::<History>(),
        "辺の長さを追加",
        before,
        &after,
    );
    crate::document::history::run(world, plantwright_core::history::Request::Undo);
    assert!(world.resource::<Annotations>().items.is_empty());
    crate::document::history::run(world, plantwright_core::history::Request::Redo);
    assert_eq!(world.resource::<Annotations>().items, after);
}

#[test]
fn note_value_text_is_first_line() {
    let (model, ids, cache) = box_model(&[([1.0; 3], [0.0; 3], [0.0; 3])]);
    let kind = AnnotationKind::Note {
        at: Anchor {
            node: ids[0],
            local: [0.0, 1.0, 0.0],
        },
        text: "チャック位置\n要確認".to_string(),
    };
    assert_eq!(value_text(&kind, &model, &cache), "チャック位置");
    let long = AnnotationKind::Note {
        at: Anchor {
            node: ids[0],
            local: [0.0, 1.0, 0.0],
        },
        text: "ワーク搬入側のストッパー位置を要確認".to_string(),
    };
    assert_eq!(
        value_text(&long, &model, &cache),
        "ワーク搬入側のストッパー…"
    );
}
