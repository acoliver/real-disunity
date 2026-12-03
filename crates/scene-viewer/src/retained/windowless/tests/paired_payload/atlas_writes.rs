use worldrunner_render_post::contracts::{AccessMode, NativeTrace, TextureRange};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NativeError {
    IncompleteTrace,
    Audit(Error),
    WriterState(WriterStateError),
}

/// Audits every original typed texture access against a separately authenticated atlas writer.
pub(super) fn verify_native_trace(
    trace: &NativeTrace,
    writer: Occurrence,
    atlas: &wgpu::Texture,
    range: &TextureRange,
) -> Result<(), NativeError> {
    if !trace.complete {
        return Err(NativeError::IncompleteTrace);
    }

    verify(&native_accesses(trace), writer, atlas, range).map_err(NativeError::Audit)
}

pub(super) fn verify_native_writer_state(
    trace: &NativeTrace,
    writer: Occurrence,
    expected_version: u32,
) -> Result<(), NativeError> {
    if !trace.complete {
        return Err(NativeError::IncompleteTrace);
    }
    let accesses = native_accesses(trace);
    verify_writer_state(&accesses, writer, expected_version).map_err(NativeError::WriterState)
}

fn native_accesses(trace: &NativeTrace) -> Vec<Access<'_, wgpu::Texture>> {
    trace
        .rows
        .iter()
        .flat_map(|operation| {
            operation
                .textures
                .iter()
                .enumerate()
                .map(move |(access, usage)| Access {
                    occurrence: Occurrence {
                        invocation: operation.invocation,
                        operation: operation.ordinal,
                        access,
                    },
                    backing: usage.view.view().texture(),
                    range: usage.view.range().clone(),
                    mode: usage.access,
                    store: usage.store,
                    version: usage.view.version(),
                    before: usage.before,
                })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Occurrence {
    pub invocation: u64,
    pub operation: usize,
    pub access: usize,
}

pub(super) struct Access<'a, T> {
    pub occurrence: Occurrence,
    pub backing: &'a T,
    pub range: TextureRange,
    pub mode: AccessMode,
    pub store: bool,
    pub version: u32,
    pub before: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WriterStateError {
    MissingWriter,
    DuplicateWriter(Occurrence),
    WrongVersion(Occurrence),
    WrongBefore(Occurrence),
}

pub(super) fn verify_writer_state<T: Eq>(
    stream: &[Access<'_, T>],
    writer: Occurrence,
    expected_version: u32,
) -> Result<(), WriterStateError> {
    let mut selected = None;
    for access in stream.iter().filter(|access| access.occurrence == writer) {
        if selected.is_some() {
            return Err(WriterStateError::DuplicateWriter(writer));
        }
        selected = Some(access);
    }
    let access = selected.ok_or(WriterStateError::MissingWriter)?;
    if access.version != expected_version {
        return Err(WriterStateError::WrongVersion(writer));
    }
    if access.before.is_some() {
        return Err(WriterStateError::WrongBefore(writer));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    MissingWriter,
    InvalidWriter(Occurrence),
    DuplicateWriter(Occurrence),
    OtherWrite(Occurrence),
}

// The caller supplies all compiled texture accesses of the original encoded operations.
pub(super) fn verify<T: Eq>(
    stream: &[Access<'_, T>],
    writer: Occurrence,
    atlas: &T,
    range: &TextureRange,
) -> Result<(), Error> {
    let mut seen = false;
    for access in stream {
        if access.occurrence == writer {
            if seen {
                return Err(Error::DuplicateWriter(writer));
            }
            if access.backing != atlas
                || &access.range != range
                || access.mode != AccessMode::Write
                || !access.store
            {
                return Err(Error::InvalidWriter(writer));
            }
            seen = true;
        } else if access.backing == atlas
            && access.mode != AccessMode::Read
            && access.range.overlaps(range)
        {
            return Err(Error::OtherWrite(access.occurrence));
        }
    }
    if !seen {
        return Err(Error::MissingWriter);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::TextureAspect::{All, DepthOnly, StencilOnly};

    const EXPECTED: Occurrence = Occurrence {
        invocation: 1,
        operation: 0,
        access: 0,
    };
    const ATLAS: &u8 = &1;
    const OTHER: &u8 = &2;
    const WHOLE: TextureRange = TextureRange::single(0, 0, All);

    fn writer() -> Access<'static, u8> {
        Access {
            occurrence: EXPECTED,
            backing: ATLAS,
            range: WHOLE,
            mode: AccessMode::Write,
            store: true,
            version: 4,
            before: None,
        }
    }

    #[test]
    fn writer_state_uses_the_selected_actual_access_and_requires_no_predecessor() {
        assert_eq!(verify_writer_state(&[writer()], EXPECTED, 4), Ok(()));

        let wrong_version = Access {
            version: 5,
            ..writer()
        };
        assert_eq!(
            verify_writer_state(&[wrong_version], EXPECTED, 4),
            Err(WriterStateError::WrongVersion(EXPECTED))
        );

        let wrong_before = Access {
            before: Some(3),
            ..writer()
        };
        assert_eq!(
            verify_writer_state(&[wrong_before], EXPECTED, 4),
            Err(WriterStateError::WrongBefore(EXPECTED))
        );

        let duplicate = [writer(), writer()];
        assert_eq!(
            verify_writer_state(&duplicate, EXPECTED, 4),
            Err(WriterStateError::DuplicateWriter(EXPECTED))
        );
    }

    #[test]
    fn coherent_copy_cannot_mask_wrong_selected_writer_version_or_before() {
        let copy_occurrence = Occurrence {
            invocation: 2,
            operation: 0,
            access: 0,
        };
        let copy = || Access {
            occurrence: copy_occurrence,
            backing: ATLAS,
            range: WHOLE,
            mode: AccessMode::Read,
            store: false,
            version: 4,
            before: Some(4),
        };
        assert_eq!(
            verify_writer_state(&[writer(), copy()], EXPECTED, 4),
            Ok(())
        );

        let wrong_actual_version = Access {
            version: 5,
            ..writer()
        };
        assert_eq!(
            verify_writer_state(&[wrong_actual_version, copy()], EXPECTED, 4),
            Err(WriterStateError::WrongVersion(EXPECTED))
        );

        let wrong_actual_before = Access {
            before: Some(3),
            ..writer()
        };
        assert_eq!(
            verify_writer_state(&[wrong_actual_before, copy()], EXPECTED, 4),
            Err(WriterStateError::WrongBefore(EXPECTED))
        );
    }

    #[test]
    fn accepts_only_the_expected_write_and_unrelated_accesses() {
        let extras = [
            Access {
                backing: OTHER,
                ..writer()
            },
            Access {
                range: TextureRange::single(1, 0, All),
                ..writer()
            },
            Access {
                range: TextureRange::single(0, 1, All),
                ..writer()
            },
            Access {
                mode: AccessMode::Read,
                ..writer()
            },
        ];
        assert_eq!(verify(&[writer()], EXPECTED, ATLAS, &WHOLE), Ok(()));
        for mut other in extras {
            other.occurrence.invocation = 2;
            assert_eq!(verify(&[writer(), other], EXPECTED, ATLAS, &WHOLE), Ok(()));
        }
        let depth = TextureRange::single(0, 0, DepthOnly);
        let stencil = Access {
            occurrence: Occurrence {
                invocation: 2,
                ..EXPECTED
            },
            range: TextureRange::single(0, 0, StencilOnly),
            ..writer()
        };
        let expected = Access {
            range: depth.clone(),
            ..writer()
        };
        assert_eq!(
            verify(&[expected, stencil], EXPECTED, ATLAS, &depth),
            Ok(())
        );
    }

    #[test]
    fn requires_exact_writer_occurrence_once() {
        assert_eq!(
            verify(&[], EXPECTED, ATLAS, &WHOLE),
            Err(Error::MissingWriter)
        );
        assert_eq!(
            verify(&[writer(), writer()], EXPECTED, ATLAS, &WHOLE),
            Err(Error::DuplicateWriter(EXPECTED)),
        );
        for occurrence in [
            Occurrence {
                invocation: 2,
                ..EXPECTED
            },
            Occurrence {
                operation: 1,
                ..EXPECTED
            },
            Occurrence {
                access: 1,
                ..EXPECTED
            },
        ] {
            let wrong = Access {
                occurrence,
                ..writer()
            };
            assert_eq!(
                verify(&[wrong], EXPECTED, ATLAS, &WHOLE),
                Err(Error::OtherWrite(occurrence))
            );
        }
    }

    #[test]
    fn exact_occurrence_must_name_exact_stored_atlas_write() {
        for bad in [
            Access {
                backing: OTHER,
                ..writer()
            },
            Access {
                range: TextureRange::single(1, 0, All),
                ..writer()
            },
            Access {
                range: TextureRange::single(0, 0, DepthOnly),
                ..writer()
            },
            Access {
                range: TextureRange {
                    mips: 0..2,
                    ..WHOLE
                },
                ..writer()
            },
            Access {
                mode: AccessMode::ReadWrite,
                ..writer()
            },
            Access {
                mode: AccessMode::Read,
                ..writer()
            },
            Access {
                store: false,
                ..writer()
            },
        ] {
            assert_eq!(
                verify(&[bad], EXPECTED, ATLAS, &WHOLE),
                Err(Error::InvalidWriter(EXPECTED))
            );
        }
    }

    #[test]
    fn rejects_any_overlapping_write_before_or_after_even_discard() {
        for overlaps in [
            TextureRange::single(0, 0, DepthOnly),
            TextureRange {
                layers: 0..2,
                ..WHOLE
            },
        ] {
            for (invocation, mode, store) in [
                (0, AccessMode::Write, true),
                (2, AccessMode::ReadWrite, true),
                (2, AccessMode::Write, false),
            ] {
                let occurrence = Occurrence {
                    invocation,
                    ..EXPECTED
                };
                let other = Access {
                    occurrence,
                    range: overlaps.clone(),
                    mode,
                    store,
                    ..writer()
                };
                let stream = if invocation == 0 {
                    [other, writer()]
                } else {
                    [writer(), other]
                };
                assert_eq!(
                    verify(&stream, EXPECTED, ATLAS, &WHOLE),
                    Err(Error::OtherWrite(occurrence))
                );
            }
        }
    }

    #[test]
    fn adapter_binds_original_trace_and_physical_texture_identity() {
        let _: fn(
            &NativeTrace,
            Occurrence,
            &wgpu::Texture,
            &TextureRange,
        ) -> Result<(), NativeError> = verify_native_trace;
        let _: u64 = EXPECTED.invocation;
    }
}
