use naga::{ArraySize, Handle, Module, TypeInner};

use crate::module::StageProgram;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BlockError {
    #[error("block {block} path {path}: global is missing")]
    MissingGlobal { block: String, path: String },
    #[error("block {block} path {path}: expected a struct")]
    NotStruct { block: String, path: String },
    #[error("block {block} path {path}: member is missing")]
    MissingMember { block: String, path: String },
    #[error("block {block} path {path}: invalid path syntax")]
    MalformedPath { block: String, path: String },
    #[error("block {block} path {path}: index is not valid for this value")]
    InvalidIndex { block: String, path: String },
    #[error("block {block} path {path}: array index is out of bounds")]
    IndexOutOfBounds { block: String, path: String },
    #[error("block {block} path {path}: runtime-sized array cannot be addressed")]
    RuntimeArray { block: String, path: String },
    #[error("block {block} path {path}: value has {actual} words, got {given}")]
    WrongWordCount {
        block: String,
        path: String,
        actual: usize,
        given: usize,
    },
    #[error("block {block} path {path}: value does not fit in {size} bytes")]
    BufferTooSmall {
        block: String,
        path: String,
        size: usize,
    },
    #[error("block {block} path {path}: value is not a scalar, vector or matrix")]
    UnsupportedValue { block: String, path: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockField {
    pub offset: usize,
    pub words: usize,
    block: String,
    path: String,
}

impl BlockField {
    #[must_use]
    pub fn shifted(self, offset: usize) -> Self {
        Self {
            offset: self.offset + offset,
            ..self
        }
    }

    pub fn put(&self, bytes: &mut [u8], words: &[u32]) -> Result<(), BlockError> {
        if words.len() != self.words {
            return Err(BlockError::WrongWordCount {
                block: self.block.clone(),
                path: self.path.clone(),
                actual: self.words,
                given: words.len(),
            });
        }
        let end = self.offset + self.words * 4;
        let Some(target) = bytes.get_mut(self.offset..end) else {
            return Err(BlockError::BufferTooSmall {
                block: self.block.clone(),
                path: self.path.clone(),
                size: bytes.len(),
            });
        };
        for (chunk, word) in target.chunks_exact_mut(4).zip(words) {
            chunk.copy_from_slice(&word.to_ne_bytes());
        }
        Ok(())
    }

    pub fn put_floats(&self, bytes: &mut [u8], values: &[f32]) -> Result<(), BlockError> {
        let words: Vec<_> = values.iter().map(|value| value.to_bits()).collect();
        self.put(bytes, &words)
    }
}

/// A zero-filled byte block described by one compiled stage's naga module.
/// Matrix values expose `columns * padded-row-stride` words. Each row's word
/// stride is rounded up to 16 bytes, matching naga's matrix column layout.
#[derive(Clone, Debug)]
pub struct ReflectedBlock {
    module: Module,
    root: Handle<naga::Type>,
    name: String,
    bytes: Vec<u8>,
    stride: Option<usize>,
}

impl ReflectedBlock {
    pub fn new(stage: &StageProgram, global: &str) -> Result<Self, BlockError> {
        let module = stage.naga_module().clone();
        let variable = module
            .global_variables
            .iter()
            .find(|(_, value)| value.name.as_deref() == Some(global))
            .map(|(_, value)| value)
            .ok_or_else(|| {
                failure(BlockError::MissingGlobal {
                    block: global.into(),
                    path: global.into(),
                })
            })?;
        let root = variable.ty;
        let TypeInner::Struct { span, .. } = module.types[root].inner else {
            return Err(failure(BlockError::NotStruct {
                block: global.into(),
                path: global.into(),
            }));
        };
        let size = span as usize;
        Ok(Self {
            module,
            root,
            name: global.into(),
            bytes: vec![0; size],
            stride: None,
        })
    }

    pub fn record(stage: &StageProgram, global: &str) -> Result<Self, BlockError> {
        let mut block = Self::new(stage, global)?;
        let TypeInner::Struct { members, .. } = &block.module.types[block.root].inner else {
            unreachable!()
        };
        for member in members {
            let TypeInner::Array {
                base,
                size: ArraySize::Dynamic,
                stride,
            } = block.module.types[member.ty].inner
            else {
                continue;
            };
            let TypeInner::Struct { span, .. } = block.module.types[base].inner else {
                return Err(failure(BlockError::NotStruct {
                    block: global.into(),
                    path: member.name.clone().unwrap_or_default(),
                }));
            };
            block.root = base;
            block.bytes = vec![0; span as usize];
            block.stride = Some(stride as usize);
            return Ok(block);
        }
        Err(failure(BlockError::RuntimeArray {
            block: global.into(),
            path: global.into(),
        }))
    }

    pub fn field(&self, path: &str) -> Result<BlockField, BlockError> {
        let parts = parse_path(path).map_err(|()| {
            failure(BlockError::MalformedPath {
                block: self.name.clone(),
                path: path.into(),
            })
        })?;
        let (ty, offset) = resolve_parts(&self.module, self.root, parts, &self.name, path)?;
        let words = field_words(&self.module, ty).ok_or_else(|| {
            failure(BlockError::UnsupportedValue {
                block: self.name.clone(),
                path: path.into(),
            })
        })?;
        Ok(BlockField {
            offset,
            words,
            block: self.name.clone(),
            path: path.to_owned(),
        })
    }

    pub fn set(&mut self, path: &str, words: &[u32]) -> Result<(), BlockError> {
        self.field(path)?.put(&mut self.bytes, words)
    }
    pub fn floats(&mut self, path: &str, values: &[f32]) -> Result<(), BlockError> {
        self.field(path)?.put_floats(&mut self.bytes, values)
    }
    pub fn get(&self, path: &str) -> Result<Vec<u32>, BlockError> {
        let field = self.field(path)?;
        let end = field.offset + field.words * 4;
        let bytes = self.bytes.get(field.offset..end).ok_or_else(|| {
            failure(BlockError::BufferTooSmall {
                block: self.name.clone(),
                path: path.into(),
                size: self.bytes.len(),
            })
        })?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_ne_bytes(*word))
            .collect())
    }
    pub fn has(&self, path: &str) -> bool {
        self.field(path).is_ok()
    }
    pub fn array_len(&self, name: &str) -> Option<usize> {
        let TypeInner::Struct { members, .. } = &self.module.types[self.root].inner else {
            return None;
        };
        let member = members
            .iter()
            .find(|member| member.name.as_deref() == Some(name))?;
        let TypeInner::Array {
            size: ArraySize::Constant(count),
            ..
        } = self.module.types[member.ty].inner
        else {
            return None;
        };
        Some(count.get() as usize)
    }
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
    #[must_use]
    pub fn stride(&self) -> usize {
        self.stride.unwrap_or(0)
    }
}

fn resolve_parts(
    module: &Module,
    mut ty: Handle<naga::Type>,
    parts: Vec<(String, Option<usize>)>,
    block: &str,
    path: &str,
) -> Result<(Handle<naga::Type>, usize), BlockError> {
    let mut offset = 0usize;
    for (name, index) in parts {
        let TypeInner::Struct { members, .. } = &module.types[ty].inner else {
            return Err(BlockError::NotStruct {
                block: block.into(),
                path: path.into(),
            });
        };
        let member = members
            .iter()
            .find(|member| member.name.as_deref() == Some(name.as_str()))
            .ok_or_else(|| BlockError::MissingMember {
                block: block.into(),
                path: path.into(),
            })?;
        ty = member.ty;
        offset += member.offset as usize;
        if let Some(index) = index {
            let (element, start) = array_element(module, ty, index, block, path)?;
            offset += start;
            ty = element;
        }
    }
    if matches!(
        module.types[ty].inner,
        TypeInner::Array {
            size: ArraySize::Dynamic,
            ..
        }
    ) {
        return Err(BlockError::RuntimeArray {
            block: block.into(),
            path: path.into(),
        });
    }
    Ok((ty, offset))
}

/// The element type of the constant-size array `ty` and the byte offset of element `index`.
fn array_element(
    module: &Module,
    ty: Handle<naga::Type>,
    index: usize,
    block: &str,
    path: &str,
) -> Result<(Handle<naga::Type>, usize), BlockError> {
    let TypeInner::Array { base, size, stride } = module.types[ty].inner else {
        return Err(BlockError::InvalidIndex {
            block: block.into(),
            path: path.into(),
        });
    };
    let ArraySize::Constant(count) = size else {
        return Err(BlockError::RuntimeArray {
            block: block.into(),
            path: path.into(),
        });
    };
    if index >= count.get() as usize {
        return Err(BlockError::IndexOutOfBounds {
            block: block.into(),
            path: path.into(),
        });
    }
    Ok((base, index * stride as usize))
}

fn field_words(module: &Module, ty: Handle<naga::Type>) -> Option<usize> {
    leaf_words(module, ty).or_else(|| match module.types[ty].inner {
        TypeInner::Struct { span, .. } => Some((span as usize).div_ceil(4)),
        TypeInner::Array {
            size: ArraySize::Constant(count),
            stride,
            ..
        } => Some((stride as usize * count.get() as usize).div_ceil(4)),
        _ => None,
    })
}

fn parse_path(path: &str) -> Result<Vec<(String, Option<usize>)>, ()> {
    path.split('.')
        .map(|segment| {
            if segment.is_empty() {
                return Err(());
            }
            if let Some((name, index)) = segment.split_once('[') {
                let digits = index.strip_suffix(']').ok_or(())?;
                if name.is_empty()
                    || digits.is_empty()
                    || !digits.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return Err(());
                }
                Ok((name.into(), Some(digits.parse().map_err(|_| ())?)))
            } else if segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                Ok((segment.into(), None))
            } else {
                Err(())
            }
        })
        .collect()
}

fn leaf_words(module: &Module, ty: Handle<naga::Type>) -> Option<usize> {
    match module.types[ty].inner {
        TypeInner::Scalar(_) => Some(1),
        TypeInner::Vector { size, .. } => Some(size as usize),
        TypeInner::Matrix { columns, rows, .. } => {
            let row_bytes = rows as usize * 4;
            Some(columns as usize * row_bytes.next_multiple_of(16) / 4)
        }
        _ => None,
    }
}

fn failure(error: BlockError) -> BlockError {
    error
}
