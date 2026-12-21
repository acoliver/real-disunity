use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace};

pub(crate) fn checker() -> SceneTexture {
    let mut bytes = Vec::new();
    for mip in 0..9 {
        let size = 256_u32 >> mip;
        for y in 0..size {
            for x in 0..size {
                let value = if mip >= 3 {
                    128
                } else if ((x << mip) / 4 + (y << mip) / 64) % 2 == 0 {
                    255
                } else {
                    0
                };
                bytes.extend([value, value, value, 255]);
            }
        }
    }
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 256,
        height: 256,
        mips: 9,
        bytes: bytes.into(),
    }
}
