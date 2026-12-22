//! Objects on the program runtime: lit surfaces, foliage and impostors.
//!
//! One program per pass context and [`PipelineKey`]. A context is what a `ScenePipelines` fixes:
//! the colour attachments and sample count of its pass, the object source it composes, the
//! winding and specular constants of the frame, and the bind group layouts the engine owns at
//! sets 0, 2 and 3. A key is a feature set (`MASKED`, `DOUBLE_SIDED`, `COVERAGE_MULTISAMPLE`,
//! `IMPOSTOR`, `RELIEF`), which picks the fragment entry point and the override constants and
//! decides the cull mode and alpha to coverage of the state.
//!
//! The engine sets are lent, as terrain lends them: the pass owner binds the frame group once for
//! the pass and the shadow and screen groups before the draws, and the runtime builds none of
//! them ([`ExternalSet`]). Set 1 is the material's own. One
//! [`PreparedSet`](worldrunner_render_program::runtime::PreparedSet) per scene material is built
//! from the resources the scene holds and bound with the pipeline the material draws with.
//!
//! The objects declare no constant layout. The 576-byte `Material` block is packed by
//! [`MaterialUniform`](crate::pipeline::MaterialUniform) and lent as a buffer, so there is one
//! source of truth for its offsets.

#[path = "contour.rs"]
mod contour;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use worldrunner_render_plan::SceneBlendKind;

use wgpu::{BindGroupLayout, Device, FrontFace, ShaderStages, TextureFormat};
use worldrunner_render_program::binding::{
    BindingAddress, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    ExternalSet, GraphicsProgram, ProgramRuntime, TargetSignature,
};
use worldrunner_render_program::state::{RasterState, RenderState};
use worldrunner_render_program::variant::{FeatureId, FeatureSet};

use super::game_material::GameMaterialProgram;
use super::layout::GeometryLayout;
use super::skin_source::{PALETTE_BINDING, skinned_source};
use crate::pipeline::{MATERIAL_UNIFORM_BYTES, MaskCoverage, PipelineKey};
use crate::renderer::depth::DepthMode;
use crate::skinning::PALETTE_ENTRY_BYTES;
use crate::terrain::program::{
    Family, Screen, declare, filtering, float, frame_bindings, object_shadow_bindings, read_only,
};

/// The engine semantics the material's bindings are filled from.
pub(crate) mod semantic {
    pub(crate) const MATERIAL: &str = "object.material";
    pub(crate) const ALBEDO: &str = "object.albedo";
    pub(crate) const NORMAL: &str = "object.normal";
    pub(crate) const ROUGH_METAL: &str = "object.rough_metal";
    pub(crate) const AMBIENT_OCCLUSION: &str = "object.ambient_occlusion";
    pub(crate) const SELF_ILLUMINATION: &str = "object.self_illumination";
    pub(crate) const SAMPLER: &str = "object.sampler";
    pub(crate) const CONTACT_HEIGHTS: &str = "object.contact_heights";
    pub(crate) const IMPOSTOR_DEPTH: &str = "object.impostor_depth";
    pub(crate) const IMPOSTOR_BORDERS: &str = "object.impostor_borders";
    pub(crate) const WIND_FIELD: &str = "object.wind_field";
    /// The scene palette, bound in the programs of skinned geometry only.
    pub(crate) const SKIN_PALETTE: &str = "object.skin_palette";
    pub(crate) const DECLARED_UNPACK: &str = "scene.declared_unpack";
    pub(crate) const INSTANCE_DATA: &str = "scene.instance_data";
    /// Declared by the frame set in the contexts that write the object-motion residual.
    pub(crate) const PREVIOUS_FRAME: &str = "scene.previous_frame";
}

const VERTEX_ENTRY: &str = crate::shader::VERTEX_ENTRY_POINT;

/// Bytes of the previous-frame block at binding 6 of the frame set.
const PREVIOUS_FRAME_BYTES: u64 = 80;

/// Bytes of the contact-height block's two header vectors, which the runtime array follows.
const CONTACT_HEADER_BYTES: u64 = 32;

impl PipelineKey {
    /// The features whose variant is this key.
    pub(crate) fn features(self) -> FeatureSet {
        let mut features = FeatureSet::new();
        for (set, name) in [
            (self.masked, "MASKED"),
            (self.double_sided, "DOUBLE_SIDED"),
            (
                matches!(self.coverage, MaskCoverage::Multisample),
                "COVERAGE_MULTISAMPLE",
            ),
            (self.sampling.is_impostor(), "IMPOSTOR"),
            (self.relief, "RELIEF"),
        ] {
            if set {
                features.insert(FeatureId::new(name));
            }
        }
        features
    }

    /// The fragment entry point the key draws with.
    pub(crate) const fn fragment_entry(self) -> &'static str {
        match (self.relief, self.masked) {
            (true, true) => "fs_relief_masked",
            (true, false) => "fs_relief_opaque",
            (false, masked) => crate::shader::fragment_entry_point(masked),
        }
    }
}

/// The bindings of the object's own set, the set 1 the material owns. Only the fragment stage
/// reads the surface maps and the relief depth; the vertex stage reads the impostor borders and
/// the wind field, and both read the material block, the sampler and the contact heights.
pub(crate) fn material_bindings() -> Vec<ResourceBinding> {
    use wgpu::TextureViewDimension::D2;
    let (fragment, vertex, both) = (
        ShaderStages::FRAGMENT,
        ShaderStages::VERTEX,
        ShaderStages::VERTEX_FRAGMENT,
    );
    let mut bindings = vec![declare(
        BindingAddress { set: 1, binding: 0 },
        semantic::MATERIAL,
        both,
        ResourceKind::Uniform {
            min_size: MATERIAL_UNIFORM_BYTES as u64,
        },
    )];
    for (binding, name) in [
        (1, semantic::ALBEDO),
        (2, semantic::NORMAL),
        (3, semantic::ROUGH_METAL),
        (4, semantic::AMBIENT_OCCLUSION),
        (5, semantic::SELF_ILLUMINATION),
    ] {
        bindings.push(declare(
            BindingAddress { set: 1, binding },
            name,
            fragment,
            float(D2),
        ));
    }
    bindings.push(declare(
        BindingAddress { set: 1, binding: 6 },
        semantic::SAMPLER,
        both,
        filtering(),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 7 },
        semantic::CONTACT_HEIGHTS,
        both,
        read_only(CONTACT_HEADER_BYTES),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 8 },
        semantic::IMPOSTOR_DEPTH,
        fragment,
        float(D2),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 9 },
        semantic::IMPOSTOR_BORDERS,
        vertex,
        float(D2),
    ));
    bindings.push(declare(
        BindingAddress {
            set: 1,
            binding: 10,
        },
        semantic::WIND_FIELD,
        vertex,
        float(D2),
    ));
    bindings
}

/// The bindings of the material set of `geometry`: the static ones, and for skinned geometry
/// the scene palette, which only the vertex stage reads.
pub(crate) fn material_bindings_of(geometry: GeometryLayout) -> Vec<ResourceBinding> {
    let mut bindings = material_bindings();
    if geometry.is_skinned() {
        bindings.push(declare(
            BindingAddress {
                set: 1,
                binding: PALETTE_BINDING,
            },
            semantic::SKIN_PALETTE,
            ShaderStages::VERTEX,
            read_only(PALETTE_ENTRY_BYTES),
        ));
    }
    bindings
}

/// What the shader reads from the frame group, set 0: terrain's bindings and the previous-frame
/// block that the velocity contexts' vertex stage reads.
fn object_frame_bindings(limits: &wgpu::Limits, source: &str) -> ResourceLayout {
    let mut bindings = frame_bindings(limits, source).bindings;
    bindings.push(declare(
        BindingAddress { set: 0, binding: 6 },
        semantic::PREVIOUS_FRAME,
        ShaderStages::VERTEX_FRAGMENT,
        ResourceKind::Uniform {
            min_size: PREVIOUS_FRAME_BYTES,
        },
    ));
    ResourceLayout::new(bindings)
}

/// The set 0 bindings an object program with `source` declares, for the stock digest test.
#[cfg(test)]
pub(crate) fn frame_bindings_for_digest(limits: &wgpu::Limits, source: &str) -> ResourceLayout {
    object_frame_bindings(limits, source)
}

/// The stored shader text of a [`Description`]: an object context's [`StoredText`], or the
/// celestial mesh text, which is not an object context.
#[derive(Clone)]
pub(crate) enum DescriptionText {
    Object(crate::object::contexts::StoredText),
    Celestial(Arc<str>),
}

/// Everything a context's programs are built from.
#[derive(Clone)]
pub(crate) struct Description {
    pub device: Device,
    pub text: DescriptionText,
    pub colors: Vec<TextureFormat>,
    pub samples: u32,
    pub front_face: FrontFace,
    /// How the pass shares its depth with the prepass: the representation, test and stencil
    /// state of every object pipeline.
    pub depth: DepthMode,
    /// The SCENE_* override constants of the fragment stage.
    pub constants: Vec<(&'static str, f64)>,
    pub frame: BindGroupLayout,
    pub shadow: Option<BindGroupLayout>,
    pub screen: Option<BindGroupLayout>,
    /// Which entry points the programs use, and for the casters their depth state.
    pub entry: Entry,
}

impl Description {
    /// The stored shader source before decal and skin composition.
    pub(crate) fn source(&self) -> &str {
        match &self.text {
            DescriptionText::Object(stored) => stored.source(),
            DescriptionText::Celestial(source) => source,
        }
    }

    /// Whether the pass writes the object-motion residual.
    pub(crate) fn previous_transforms(&self) -> bool {
        match &self.text {
            DescriptionText::Object(stored) => stored.previous_transforms(),
            DescriptionText::Celestial(_) => false,
        }
    }
}

/// The entry points a context's programs are made from.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Entry {
    /// The forward pass: the shared vertex entry point and the key's fragment entry point.
    Forward,
    Blend(SceneBlendKind, bool),
    /// Read-only Equal-depth visible IDs, without stencil ownership or lighting.
    Contour,
    /// The shadow casters: a depth-only pass into a directional map, drawn with the caster entry
    /// points and the map's depth test and bias.
    Caster(Caster),
    /// The camera-relative celestial bodies, drawn into the sky's mesh target with the
    /// celestial entry points.
    Celestial,
    /// The engine G-buffer of a deferred route: only game-declared levels draw, with the game
    /// material program's vertex and G-buffer entries, into the route's targets.
    Gbuffer,
}

/// The depth state of a directional map's casters.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caster {
    pub compare: wgpu::CompareFunction,
    pub bias: wgpu::DepthBiasState,
}

/// The vertex and fragment entry points of the casters and of the celestial bodies.
const CASTER_VERTEX: &str = "vs_shadow";
const CASTER_OPAQUE: &str = "fs_depth_opaque";
const CASTER_MASKED: &str = "fs_depth_masked";
const CELESTIAL_VERTEX: &str = "vs_celestial";
const CELESTIAL_OPAQUE: &str = "fs_celestial_opaque";
const CELESTIAL_MASKED: &str = "fs_celestial_masked";

/// The key whose caster `key` draws with. A directional map tells apart only whether a key is an
/// impostor and the two lowest bits of its index (masked and double-sided): relief is flat in the
/// map, and one sample has no coverage choice. Every key casts as the first key of its family, so
/// the casters share eight pipelines among the keys.
pub(crate) fn caster_key(key: PipelineKey) -> PipelineKey {
    PipelineKey::ALL[usize::from(key.sampling.is_impostor()) * 16 + key.index() % 4]
}

static CONTEXTS: AtomicU64 = AtomicU64::new(0);

/// The object programs of one `ScenePipelines`: made on first use, one per pipeline key.
#[derive(Clone)]
pub(crate) struct Context(Arc<ContextState>);

struct ContextState {
    id: u64,
    description: Description,
    family: Family,
    screen: Option<Screen>,
    contour_layout: Option<BindGroupLayout>,
    declared_unpack_layout: BindGroupLayout,
    contour: parking_lot::RwLock<Option<Context>>,
    blends: parking_lot::RwLock<BTreeMap<(SceneBlendKind, bool), Context>>,
    gbuffers: parking_lot::RwLock<Vec<(Vec<TextureFormat>, Context)>>,
    contour_groups: parking_lot::RwLock<BTreeMap<u8, wgpu::BindGroup>>,
    contour_counts: parking_lot::RwLock<BTreeMap<u8, worldrunner_render_gpu::census::CensusEntry>>,
    vertex: parking_lot::RwLock<BTreeMap<GeometryLayout, StageProgram>>,
    programs: parking_lot::RwLock<BTreeMap<(GeometryLayout, FeatureSet), GraphicsProgram>>,
    /// Set only by tests that compare depth-only casters with fragment casters.
    keep_fragments: std::sync::atomic::AtomicBool,
}

/// A context that does not keep its programs alive.
#[derive(Clone, Debug)]
pub(crate) struct WeakContext(std::sync::Weak<ContextState>);

impl WeakContext {
    pub(crate) fn alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("id", &self.0.id)
            .field("programs", &self.0.programs.read().len())
            .finish_non_exhaustive()
    }
}

impl Context {
    pub(crate) fn new(description: Description, family: &Family) -> Self {
        if let DescriptionText::Object(stored) = &description.text
            && let Some(expected) = stored.entry()
        {
            assert_eq!(
                crate::object::contexts::EntryClass::of(&description.entry),
                expected,
                "context entry must match its recorded inputs"
            );
        }
        let screen = description
            .screen
            .as_ref()
            .and_then(|_| Screen::of(description.source()));
        Self(Arc::new(ContextState {
            id: CONTEXTS.fetch_add(1, Ordering::Relaxed),
            contour_layout: matches!(description.entry, Entry::Contour)
                .then(|| contour::layout(&description.device)),
            declared_unpack_layout: declared_unpack_layout(&description.device),
            contour: parking_lot::RwLock::default(),
            blends: parking_lot::RwLock::default(),
            gbuffers: parking_lot::RwLock::default(),
            contour_groups: parking_lot::RwLock::default(),
            contour_counts: parking_lot::RwLock::default(),
            description,
            family: family.clone(),
            screen,
            vertex: parking_lot::RwLock::default(),
            programs: parking_lot::RwLock::default(),
            keep_fragments: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// Whether the context draws the shadow casters, which cast as fewer keys and materials than
    /// the forward pass draws with.
    pub(crate) fn is_caster(&self) -> bool {
        matches!(self.0.description.entry, Entry::Caster(_))
    }

    pub(crate) fn blend(&self, kind: SceneBlendKind, depth_write: bool) -> Self {
        self.0
            .blends
            .write()
            .entry((kind, depth_write))
            .or_insert_with(|| {
                use crate::object::contexts::{ObjectContextInputs, StoredText, TextOrigin};
                let mut description = self.0.description.clone();
                description.text = match &description.text {
                    DescriptionText::Object(stored) => match stored.origin() {
                        TextOrigin::Inputs(ObjectContextInputs::Alpha(alpha)) => {
                            DescriptionText::Object(StoredText::built(ObjectContextInputs::Blend {
                                alpha: *alpha,
                                kind,
                                depth_write,
                            }))
                        }
                        TextOrigin::Inputs(other) => {
                            panic!("blend of a non-alpha context: {other:?}")
                        }
                        #[cfg(test)]
                        TextOrigin::Verbatim(_) => description.text.clone(),
                    },
                    DescriptionText::Celestial(_) => panic!("blend of a celestial context"),
                };
                description.entry = Entry::Blend(kind, depth_write);
                description.colors.truncate(1);
                Self::new(description, &self.0.family)
            })
            .clone()
    }

    /// The G-buffer context of this pass for a route whose targets have `colors`: single-sample,
    /// with its own depth and only the frame set, so its programs bind nothing a G-buffer pass
    /// does not hold.
    pub(crate) fn gbuffer(&self, colors: &[TextureFormat]) -> Self {
        if let Some((_, context)) = self.0.gbuffers.read().iter().find(|(c, _)| c == colors) {
            return context.clone();
        }
        let mut description = self.0.description.clone();
        description.entry = Entry::Gbuffer;
        description.colors = colors.to_vec();
        description.samples = 1;
        description.depth = DepthMode::Independent;
        description.shadow = None;
        description.screen = None;
        let context = Self::new(description, &self.0.family);
        self.0
            .gbuffers
            .write()
            .push((colors.to_vec(), context.clone()));
        context
    }

    /// Whether the context draws an engine G-buffer, which only game-declared levels draw into.
    pub(crate) fn is_gbuffer(&self) -> bool {
        matches!(self.0.description.entry, Entry::Gbuffer)
    }

    /// Makes every caster draw of the context use the coverage fragment stage.
    #[cfg(test)]
    pub(crate) fn keep_fragments_for_test(&self) {
        self.0.keep_fragments.store(true, Ordering::Relaxed);
    }

    /// Whether the casters of the context may draw without a fragment stage.
    pub(crate) fn casts_depth_only(&self) -> bool {
        !self.0.keep_fragments.load(Ordering::Relaxed)
    }

    /// The recorded inputs of this context; panics on test verbatim texts and celestial contexts.
    #[cfg(test)]
    pub(crate) fn inputs(&self) -> crate::object::contexts::ObjectContextInputs {
        match &self.0.description.text {
            DescriptionText::Object(stored) => stored.inputs(),
            DescriptionText::Celestial(_) => panic!("celestial contexts have no object inputs"),
        }
    }

    /// The source this context stores, before the decal and skin composition of `vertex`.
    #[cfg(test)]
    pub(crate) fn stored_source(&self) -> &str {
        self.0.description.source()
    }

    #[cfg(test)]
    pub(crate) fn entry(&self) -> Entry {
        self.0.description.entry
    }

    #[cfg(test)]
    pub(crate) fn screen(&self) -> Option<Screen> {
        self.0.screen
    }

    #[cfg(test)]
    pub(crate) fn writes_previous_transforms(&self) -> bool {
        self.0.description.previous_transforms()
    }

    #[cfg(test)]
    pub(crate) fn has_stock_forward_program(&self, layout: &BindGroupLayout) -> bool {
        matches!(self.0.description.entry, Entry::Forward)
            && self.0.description.frame == *layout
            && !self
                .0
                .description
                .source()
                .contains(crate::draw::local_light_diagnostics::HISTOGRAM_SHADER_MARKER)
            && !self.0.programs.read().is_empty()
    }

    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }

    pub(crate) fn downgrade(&self) -> WeakContext {
        WeakContext(Arc::downgrade(&self.0))
    }

    pub(crate) fn family(&self) -> &Family {
        &self.0.family
    }

    pub(crate) fn device(&self) -> &Device {
        &self.0.description.device
    }

    /// Whether the pass the context draws into writes the object-motion residual, so that its
    /// pipelines read the previous-instance buffer.
    pub(crate) fn previous_transforms(&self) -> bool {
        self.0.description.previous_transforms()
    }

    /// The pass the context draws into.
    ///
    /// # Errors
    /// Fails when the attachments are not ones the runtime draws into.
    pub(crate) fn signature(&self) -> Result<TargetSignature, ProgramError> {
        if matches!(self.0.description.entry, Entry::Caster(_)) {
            return TargetSignature::depth_only(worldrunner_render_shadow::DEPTH_FORMAT, 1);
        }
        TargetSignature::attachments(
            &self.0.description.colors,
            Some(self.0.description.depth.format()),
            self.0.description.samples,
        )
    }

    /// Objects write every attachment of their pass, with no blend. The cull mode and alpha to
    /// coverage are the key's, and the depth and stencil state is the pass's [`DepthMode`] for a
    /// drawing that writes depth: the translation [`DepthMode::render_state`] that terrain and
    /// objects share, so forward depth reuse (equal depth and stencil at one sample) holds.
    pub(crate) fn state(&self, key: PipelineKey) -> RenderState {
        let description = &self.0.description;
        if let Entry::Caster(caster) = description.entry {
            return RenderState {
                raster: RasterState {
                    cull: caster_key(key).cull_mode(),
                    front_face: FrontFace::Ccw,
                    alpha_to_coverage: false,
                },
                depth: Some(worldrunner_render_program::state::DepthState {
                    test: caster.compare,
                    write: true,
                    bias: caster.bias,
                }),
                colors: Vec::new(),
                stencil: None,
            };
        }
        let mut state = description.depth.render_state(
            description.colors.len(),
            RasterState {
                cull: key.cull_mode(),
                front_face: description.front_face,
                alpha_to_coverage: key.alpha_to_coverage(description.samples),
            },
        );
        match description.entry {
            Entry::Contour => state = contour::state(state),
            Entry::Blend(kind, depth_write) => {
                state.depth.as_mut().expect("blend depth test").write = depth_write;
                state.colors[0].as_mut().expect("blend colour").blend =
                    Some(super::blend::blend_state(kind));
            }
            _ => {}
        }
        state
    }

    fn external(&self) -> Vec<ExternalSet> {
        let description = &self.0.description;
        let mut sets = vec![ExternalSet {
            set: 0,
            layout: description.frame.clone(),
            bindings: object_frame_bindings(&description.device.limits(), description.source()),
        }];
        if let Some(layout) = &self.0.contour_layout {
            sets.push(ExternalSet {
                set: 2,
                layout: layout.clone(),
                bindings: contour::bindings(),
            });
        }
        if let Some(shadow) = &description.shadow {
            sets.push(ExternalSet {
                set: 2,
                layout: shadow.clone(),
                bindings: object_shadow_bindings(description.source()),
            });
        }
        if let (Some(layout), Some(screen)) = (&description.screen, self.0.screen) {
            sets.push(ExternalSet {
                set: 3,
                layout: layout.clone(),
                bindings: screen.bindings(),
            });
        }
        sets
    }

    /// The declared-level uniform is lent only to game programs, at a set unused by their
    /// caster and G-buffer contexts.
    fn declared_external(&self) -> Vec<ExternalSet> {
        let mut sets = self.external();
        let set = 3;
        let layout = self.0.declared_unpack_layout.clone();
        sets.push(ExternalSet {
            set,
            layout,
            bindings: ResourceLayout::new(vec![
                declare(
                    BindingAddress { set, binding: 0 },
                    semantic::DECLARED_UNPACK,
                    ShaderStages::VERTEX,
                    ResourceKind::Uniform { min_size: 16 },
                ),
                declare(
                    BindingAddress { set, binding: 1 },
                    semantic::INSTANCE_DATA,
                    ShaderStages::VERTEX_FRAGMENT,
                    read_only(16),
                ),
            ]),
        });
        sets
    }

    /// The vertex stage every key of `geometry` shares, parsed once per context.
    fn vertex(&self, geometry: GeometryLayout) -> Result<StageProgram, ProgramError> {
        if let Some(vertex) = self.0.vertex.read().get(&geometry) {
            return Ok(vertex.clone());
        }
        let source = crate::draw::decals::shader_source(
            self.0.description.source(),
            &self.0.description.device.limits(),
        );
        let source: Arc<str> = if geometry.is_skinned() {
            Arc::from(skinned_source(&source))
        } else {
            Arc::from(source)
        };
        let vertex = StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(source),
                entry_point: match self.0.description.entry {
                    Entry::Forward | Entry::Contour | Entry::Blend(..) | Entry::Gbuffer => {
                        VERTEX_ENTRY
                    }
                    Entry::Caster(_) => CASTER_VERTEX,
                    Entry::Celestial => CELESTIAL_VERTEX,
                }
                .to_owned(),
                kind: StageKind::Vertex,
            },
            declarations(geometry),
        )?;
        self.0.vertex.write().insert(geometry, vertex.clone());
        Ok(vertex)
    }

    /// The program a pipeline index names, built on first use: the caster of a depth-only index
    /// has no fragment stage.
    ///
    /// # Errors
    /// As [`Self::program`].
    pub(crate) fn program_at(
        &self,
        runtime: &ProgramRuntime,
        index: usize,
        geometry: GeometryLayout,
    ) -> Result<GraphicsProgram, ProgramError> {
        let key = crate::pipeline::material_key(index);
        if crate::pipeline::depth_only(index) {
            return self.depth_only_program(runtime, key, geometry);
        }
        self.program(runtime, key, geometry)
    }

    /// The caster of `key` for `geometry` with no fragment stage, built on first use. The vertex
    /// stage is the one the caster with a fragment stage draws with.
    fn depth_only_program(
        &self,
        runtime: &ProgramRuntime,
        key: PipelineKey,
        geometry: GeometryLayout,
    ) -> Result<GraphicsProgram, ProgramError> {
        assert!(
            self.is_caster() && !key.masked && !key.sampling.is_impostor(),
            "only an opaque caster has a form with no fragment stage"
        );
        let mut features = caster_key(key).features();
        features.insert(FeatureId::new("DEPTH_ONLY"));
        if let Some(program) = self.0.programs.read().get(&(geometry, features.clone())) {
            return Ok(program.clone());
        }
        let vertex = self.vertex(geometry)?;
        let program = runtime.vertex_only_program_in(&vertex, &self.external())?;
        self.0
            .programs
            .write()
            .insert((geometry, features), program.clone());
        Ok(program)
    }

    /// The program of `key` for `geometry`, built on first use.
    ///
    /// # Errors
    /// Fails when the composed source does not parse, a declaration does not match what the
    /// entry points use, the device cannot hold the layout, or the pass writes object motion
    /// and the geometry is skinned, which has no previous-pose form yet.
    pub(crate) fn program(
        &self,
        runtime: &ProgramRuntime,
        key: PipelineKey,
        geometry: GeometryLayout,
    ) -> Result<GraphicsProgram, ProgramError> {
        let description = &self.0.description;
        let key = if matches!(description.entry, Entry::Caster(_)) {
            caster_key(key)
        } else {
            key
        };
        if geometry.is_skinned() && self.previous_transforms() {
            return Err(ProgramError::UnsupportedState {
                what: "skinned geometry in a pass that writes object motion",
            });
        }
        let features = key.features();
        if let Some(program) = self.0.programs.read().get(&(geometry, features.clone())) {
            return Ok(program.clone());
        }
        let vertex = self.vertex(geometry)?;
        // One parse serves the vertex stage and every fragment entry point. Only the fragment
        // stage reads the specialization constants.
        let mut constants = description.constants.clone();
        constants.extend(key.fragment_constants(description.samples));
        if let Entry::Blend(kind, _) = description.entry {
            constants.push((
                "SCENE_ADDITIVE_BLEND",
                f64::from(kind == SceneBlendKind::Additive),
            ));
            constants.push((
                "SCENE_PREMULTIPLY_BLEND",
                f64::from(kind == SceneBlendKind::Premultiplied),
            ));
        }
        let entry = match (description.entry, key.masked) {
            (Entry::Caster(_), true) => CASTER_MASKED,
            (Entry::Caster(_), false) => CASTER_OPAQUE,
            (Entry::Celestial, true) => CELESTIAL_MASKED,
            (Entry::Celestial, false) => CELESTIAL_OPAQUE,
            (Entry::Forward, _) => key.fragment_entry(),
            (Entry::Blend(..), _) if key.relief => "fs_relief_blend",
            (Entry::Blend(..), _) => "fs_blend",
            (Entry::Contour, _) => contour::entry(key),
            (Entry::Gbuffer, _) => {
                return Err(ProgramError::UnsupportedState {
                    what: "an engine-format level drawn into the engine G-buffer",
                });
            }
        };
        let fragment = vertex
            .sibling(entry, StageKind::Fragment)?
            .with_declarations(declarations(geometry))
            .with_overrides(&constants)?;
        let program = runtime.graphics_program_in(&vertex, &fragment, &self.external())?;
        self.0
            .programs
            .write()
            .insert((geometry, features), program.clone());
        Ok(program)
    }

    /// The features of the program `key` selects in this context: casters cast as their caster
    /// key.
    pub(crate) fn program_features(&self, key: PipelineKey) -> FeatureSet {
        if matches!(self.0.description.entry, Entry::Caster(_)) {
            caster_key(key).features()
        } else {
            key.features()
        }
    }

    /// The program of `key` built from a game's material program, which replaces the engine
    /// source for levels of its declared format. Casters cast with its vertex stage alone, or with
    /// its masked caster entry when the key is masked. The caller keeps what it builds.
    ///
    /// # Errors
    /// Fails when the game source does not parse, its entry points do not match the declared
    /// resources, or the device cannot hold the layout.
    pub(crate) fn declared_program(
        &self,
        runtime: &ProgramRuntime,
        key: PipelineKey,
        game: &GameMaterialProgram,
    ) -> Result<GraphicsProgram, ProgramError> {
        let caster = matches!(self.0.description.entry, Entry::Caster(_));
        let key = if caster { caster_key(key) } else { key };
        let declarations = || StageDeclarations {
            resources: game.material_layout.clone(),
            constants: Vec::new(),
        };
        let vertex = StageProgram::new(
            StageModule {
                source: game.source.clone(),
                entry_point: game.vertex_entry.clone(),
                kind: StageKind::Vertex,
            },
            declarations(),
        )?;
        if caster && !key.masked {
            return runtime.vertex_only_program_in(&vertex, &self.declared_external());
        }
        let entry = if caster {
            &game.masked_caster_entry
        } else {
            &game.fragment_entry
        };
        let fragment = vertex
            .sibling(entry, StageKind::Fragment)?
            .with_declarations(declarations());
        runtime.graphics_program_in(&vertex, &fragment, &self.declared_external())
    }
}

fn declared_unpack_layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("declared level unpack"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(16),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(16),
                },
                count: None,
            },
        ],
    })
}

fn declarations(geometry: GeometryLayout) -> StageDeclarations {
    StageDeclarations {
        resources: ResourceLayout::new(material_bindings_of(geometry)),
        constants: Vec::new(),
    }
}
