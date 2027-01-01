use super::test_rig::Rig;
use super::{PageArrays, PageArraysDescription, PagePlan, PageRequest, PageWrite};

pub(super) fn arrays(slots: u32) -> PageArrays<u32> {
    PageArrays::new(PageArraysDescription {
        page_slots: slots,
        page_targets: vec!["frame start kept"],
        source_layers: 0,
        source_targets: Vec::new(),
        requirement_targets: Vec::new(),
    })
}

pub(super) fn sourced_arrays(slots: u32) -> PageArrays<u32> {
    PageArrays::new(PageArraysDescription {
        page_slots: slots,
        page_targets: vec!["frame start kept"],
        source_layers: 1,
        source_targets: vec!["page source"],
        requirement_targets: Vec::new(),
    })
}

pub(super) fn request(keys: &[u32]) -> PageRequest<u32> {
    PageRequest {
        pages: keys.to_vec(),
        requirements: Vec::new(),
    }
}

pub(super) fn frame(
    rig: &Rig,
    submit: bool,
    action: impl FnOnce(&mut worldrunner_render_gpu::submission::Publications),
) {
    let prepared = rig
        .context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            action(owner);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap();
    if submit {
        prepared.submit().unwrap().index().unwrap();
    } else {
        prepared.cancel();
    }
}

pub(super) fn write_page(rig: &Rig, pages: &mut PageArrays<u32>, key: u32) {
    let write = PageWrite {
        target: "frame start kept",
        layer: 0,
        mip: 0,
    };
    let authority = rig.context.submission();
    authority
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages
                .begin(owner, |_settled| request(&[key]), &rig.targets)
                .unwrap();
            let layer = plan
                .pages()
                .iter()
                .find(|(page, _, _)| *page == key)
                .unwrap()
                .1;
            let write = PageWrite { layer, ..write };
            pages
                .record(
                    owner.clone(),
                    super::PageWork::Page(key),
                    &[write],
                    &rig.targets,
                )
                .unwrap();
            rig.stage_write(owner, write);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
}

pub(super) fn inspect(rig: &Rig, pages: &mut PageArrays<u32>, keys: &[u32]) -> PagePlan<u32> {
    let mut plan = None;
    frame(rig, false, |owner| {
        plan = Some(
            pages
                .begin(owner, |_settled| request(keys), &rig.targets)
                .unwrap(),
        );
    });
    plan.unwrap()
}

pub(super) fn write_source(rig: &Rig, pages: &mut PageArrays<u32>, key: u32) {
    frame(rig, true, |owner| {
        let plan = pages
            .begin(owner, |_settled| request(&[key]), &rig.targets)
            .unwrap();
        let write = PageWrite {
            target: "page source",
            layer: plan.sources()[0].1,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Source(key),
                &[write],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, write);
    });
}

pub(super) fn write_requirements(rig: &Rig, pages: &mut PageArrays<u32>, writes: &[PageWrite]) {
    frame(rig, true, |owner| {
        pages
            .begin(owner, |_settled| request(&[]), &rig.targets)
            .unwrap();
        pages
            .record(
                owner.clone(),
                super::PageWork::Requirements,
                writes,
                &rig.targets,
            )
            .unwrap();
        for &write in writes {
            rig.stage_write(owner, write);
        }
    });
}
