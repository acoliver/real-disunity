//! Merging the counts one draw list made into the counts of the build.
//!
//! A list is planned against counts of its own, which hold exactly what it adds. The build's counts
//! take them in with [`DrawCounts::absorb`], whether the list was planned or replayed, so both ways
//! leave the same counts.

use std::collections::BTreeMap;

use super::counts::DrawCounts;

/// Adds the counts of `other` to `into`, key by key.
fn add_all<K: Ord + Clone>(into: &mut BTreeMap<K, usize>, other: &BTreeMap<K, usize>) {
    for (key, count) in other {
        if let Some(held) = into.get_mut(key) {
            *held += count;
        } else {
            into.insert(key.clone(), *count);
        }
    }
}

impl DrawCounts {
    /// Takes in what a list added: counts add, names join, and rows that name the same cause merge
    /// in the order each cause first appeared.
    pub(super) fn absorb(&mut self, list: &Self) {
        self.unmatched += list.unmatched;
        self.missing_texture += list.missing_texture;
        self.stand_in_draws += list.stand_in_draws;
        self.missing_channel += list.missing_channel;
        self.feedback_loop += list.feedback_loop;
        self.partial_mips += list.partial_mips;
        self.programs_built += list.programs_built;
        self.program_time += list.program_time;
        add_all(&mut self.missing_textures, &list.missing_textures);
        add_all(&mut self.missing_buffers, &list.missing_buffers);
        add_all(&mut self.stand_ins, &list.stand_ins);
        add_all(&mut self.missing_channels, &list.missing_channels);
        add_all(&mut self.feedback_loops, &list.feedback_loops);
        for name in &list.texture_lookups {
            if !self.texture_lookups.contains(name) {
                self.texture_lookups.insert(name.clone());
            }
        }
        self.absorb_rows(list);
    }

    fn absorb_rows(&mut self, list: &Self) {
        for row in &list.defaulted {
            let held = self.defaulted.iter_mut().find(|held| {
                (held.channel, held.input, held.format) == (row.channel, row.input, row.format)
            });
            match held {
                Some(held) => held.draws += row.draws,
                None => self.defaulted.push(row.clone()),
            }
        }
        for row in &list.unmatched_passes {
            let held = self.unmatched_passes.iter_mut().find(|held| {
                (&held.key, &held.selected, &held.tags, held.passes)
                    == (&row.key, &row.selected, &row.tags, row.passes)
            });
            match held {
                Some(held) => held.draws += row.draws,
                None => self.unmatched_passes.push(row.clone()),
            }
        }
        for row in &list.partial_reads {
            let held = self.partial_reads.iter_mut().find(|held| {
                (
                    &held.texture,
                    held.written,
                    held.total,
                    &held.key,
                    &held.tag,
                ) == (&row.texture, row.written, row.total, &row.key, &row.tag)
            });
            match held {
                Some(held) => held.reads += row.reads,
                None => self.partial_reads.push(row.clone()),
            }
        }
        self.cameras.extend(list.cameras.iter().cloned());
        self.lists.extend(list.lists.iter().cloned());
        self.camera_causes
            .extend(list.camera_causes.iter().cloned());
        self.passes.extend(list.passes.iter().cloned());
    }
}

#[cfg(test)]
mod tests {
    use super::DrawCounts;

    #[test]
    fn absorb_unions_texture_lookups_without_changing_names() {
        let mut into = DrawCounts::default();
        into.texture_lookups.insert("_Shared".to_owned());
        let mut list = DrawCounts::default();
        list.texture_lookups.insert("_Shared".to_owned());
        list.texture_lookups.insert("_Added".to_owned());

        into.absorb(&list);

        assert_eq!(into.texture_lookups, list.texture_lookups);
    }
}
