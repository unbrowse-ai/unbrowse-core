//! A refused profile's replacement: a clean browser asks the site again, and what the site accepts takes the refused
//! profile's place (kept under `refused/`). The swap's two renames are recorded first, so the next launch of that
//! profile finishes one a process died in.

/// A profile opened only to ask the site a question. It goes when the asking ends, however it ends: a walk's caller can
/// drop it mid-walk, and nothing after that await would run.
pub(super) struct Throwaway(pub(super) Option<String>);

impl Throwaway {
    /// The walk ended leaving this profile with a use: what the site accepted, or a window a person is finishing in.
    pub(super) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Throwaway {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A throwaway profile beside the remembered one, for asking the site whether
/// its refusal was about what the remembered browser held. It shares the
/// remembered profile's directory, so a rename can put it in its place.
pub(super) fn fresh_beside(remembered: &str) -> String {
    let parent = std::path::Path::new(remembered)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    parent.join(uuid::Uuid::new_v4().to_string()).to_string_lossy().into_owned()
}

/// Where a replacement in progress is recorded, beside the profile it replaces.
pub(super) fn replacing_record(remembered: &std::path::Path) -> std::path::PathBuf {
    let name = remembered.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    remembered.with_file_name(format!(".{name}.replacing"))
}

/// What is left to do for a replacement that stopped part way, from what stands on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Interrupted {
    /// The profile stands at its name: the replacement never started, or it finished. Only the record is left to go.
    Settled,
    /// The profile went aside and the accepted browser still waits: it takes the name, as it was going to.
    Finish,
    /// The profile went aside and the accepted browser is gone: the one set aside is all there is, so it comes back.
    Restore,
}

pub(super) fn interrupted(remembered: bool, aside: bool, accepted: bool) -> Interrupted {
    match (remembered, accepted, aside) {
        (false, true, _) => Interrupted::Finish,
        (false, false, true) => Interrupted::Restore,
        _ => Interrupted::Settled,
    }
}

/// Finishes a replacement a process died in the middle of, so a walk never opens an empty profile at a name whose
/// browser is one rename away. A record that can't be read was never finished being written, and it is written before
/// anything moves, so nothing moved.
pub(crate) fn finish_replacing(remembered: &std::path::Path) {
    let record = replacing_record(remembered);
    let Ok(text) = std::fs::read_to_string(&record) else { return };
    let moves = serde_json::from_str::<serde_json::Value>(&text).ok();
    let path = |key: &str| moves.as_ref().and_then(|m| m.get(key)).and_then(|v| v.as_str()).map(std::path::PathBuf::from);
    if let (Some(aside), Some(accepted)) = (path("aside"), path("accepted")) {
        let moved = match interrupted(remembered.exists(), aside.exists(), accepted.exists()) {
            Interrupted::Finish => std::fs::rename(&accepted, remembered),
            Interrupted::Restore => std::fs::rename(&aside, remembered),
            Interrupted::Settled => Ok(()),
        };
        // The record stays while the move can't be made: it is all that says where the profile went.
        if let Err(e) = moved {
            eprintln!("   [mint] a replacement of {} that stopped part way can't be finished ({e})", remembered.display());
            return;
        }
    }
    let _ = std::fs::remove_file(&record);
}

/// What the site accepted takes the refused profile's place, so the next walk
/// opens from a browser the site agreed with. The refused one is kept, moved
/// under `refused/` in the same directory: it may hold a sign-in its owner wants
/// back, and a folder that is not a profile name keeps it out of the way.
///
/// Two renames can't be one, so what they will do is written down first: a process that dies between them leaves the
/// profile's name empty, and the next launch reads the record and finishes (`finish_replacing`).
pub(super) fn replace_profile(remembered: &str, accepted: &str) {
    let path = std::path::Path::new(remembered);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let aside = parent.join("refused").join(format!("{name}.{stamp}"));
    let record = replacing_record(path);
    // Nothing to set aside (a first walk, or the profile already gone): the accepted browser simply takes the name. A
    // profile that is there and can't be moved aside is kept as it is, with the clean browser left beside it: it may
    // hold a sign-in its owner wants back, so it is never deleted to make room.
    let there = path.exists();
    if there {
        let moves = serde_json::json!({ "aside": aside, "accepted": accepted }).to_string();
        let set_aside = std::fs::create_dir_all(aside.parent().unwrap_or(parent))
            .and_then(|()| write_synced(&record, &moves))
            .and_then(|()| std::fs::rename(remembered, &aside));
        if let Err(e) = set_aside {
            let _ = std::fs::remove_file(&record);
            eprintln!("   [mint] the site refused this browser's memory, but {remembered} couldn't be set aside ({e}): it is kept, and the clean browser stays at {accepted}");
            return;
        }
    }
    if let Err(e) = std::fs::rename(accepted, remembered) {
        // The name must not stay empty: the next walk would open a new profile there, with the owner's out of sight.
        if there {
            let _ = std::fs::rename(&aside, remembered);
            let _ = std::fs::remove_file(&record);
        }
        eprintln!("   [mint] the clean browser at {accepted} couldn't take {remembered}'s place ({e})");
        return;
    }
    let _ = std::fs::remove_file(&record);
    eprintln!(
        "   [mint] the site refused this browser's memory; a clean browser took its place, the old one kept at {}",
        aside.display()
    );
}

/// Writes `text` to `path` and waits for the disk, so nothing that follows can reach it first.
pub(super) fn write_synced(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A site accepts a browser with no past, so that browser is what the next
    /// walk opens from; the refused one is kept, out of the profiles' way.
    #[test]
    fn the_accepted_browser_takes_the_refused_profiles_place() {
        let dir = std::env::temp_dir().join(format!("core-adopt-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let remembered = dir.join("site.example");
        let accepted = fresh_beside(&remembered.to_string_lossy());
        std::fs::create_dir_all(&remembered).unwrap();
        std::fs::write(remembered.join("marker"), "old").unwrap();
        std::fs::create_dir_all(&accepted).unwrap();
        std::fs::write(std::path::Path::new(&accepted).join("marker"), "new").unwrap();
        // The clean browser is opened beside the remembered profile, so a
        // rename can put it in its place.
        assert_eq!(std::path::Path::new(&accepted).parent(), Some(dir.as_path()));

        replace_profile(&remembered.to_string_lossy(), &accepted);
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "new");
        assert!(!std::path::Path::new(&accepted).exists());
        let kept: Vec<String> = std::fs::read_dir(dir.join("refused"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(kept[0].starts_with("site.example."), "{kept:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refused profile that can't be moved aside (here a file stands where the `refused` folder goes) is never
    /// deleted to make room: it may hold a sign-in its owner wants back. The clean browser stays beside it.
    #[test]
    fn a_profile_that_cant_be_set_aside_is_kept() {
        let dir = std::env::temp_dir().join(format!("core-keep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let remembered = dir.join("site.example");
        let accepted = fresh_beside(&remembered.to_string_lossy());
        std::fs::create_dir_all(&remembered).unwrap();
        std::fs::write(remembered.join("marker"), "old").unwrap();
        std::fs::create_dir_all(&accepted).unwrap();
        std::fs::write(dir.join("refused"), "a file, not a folder").unwrap();

        replace_profile(&remembered.to_string_lossy(), &accepted);
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "old", "the old profile is kept");
        assert!(std::path::Path::new(&accepted).exists(), "the clean browser is left beside it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A process that dies between the two renames leaves the profile's name empty. Each place it can stop has one way
    /// on, read from what stands on disk.
    #[test]
    fn a_replacement_that_stopped_part_way_has_one_way_on() {
        // Stopped before anything moved, or after everything did.
        assert_eq!(interrupted(true, false, true), Interrupted::Settled);
        assert_eq!(interrupted(true, true, false), Interrupted::Settled);
        // Stopped between the renames.
        assert_eq!(interrupted(false, true, true), Interrupted::Finish);
        // The clean browser went missing while it waited: the one set aside comes back.
        assert_eq!(interrupted(false, true, false), Interrupted::Restore);
        assert_eq!(interrupted(false, false, false), Interrupted::Settled);
    }

    /// The name a replacement emptied is filled from its record, by whoever opens that profile next.
    #[test]
    fn a_replacement_a_process_died_in_is_finished_by_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let remembered = dir.path().join("site.example");
        let accepted = dir.path().join("clean");
        let aside = dir.path().join("refused").join("site.example.1");
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("marker"), "old").unwrap();
        std::fs::create_dir_all(&accepted).unwrap();
        std::fs::write(accepted.join("marker"), "new").unwrap();
        let moves = serde_json::json!({ "aside": aside, "accepted": accepted }).to_string();
        std::fs::write(replacing_record(&remembered), &moves).unwrap();

        finish_replacing(&remembered);
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "new");
        assert!(!replacing_record(&remembered).exists());

        // The accepted browser gone with the process: what was set aside is the profile again.
        std::fs::remove_dir_all(&remembered).unwrap();
        std::fs::write(replacing_record(&remembered), &moves).unwrap();
        finish_replacing(&remembered);
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "old");

        // A record cut short was written before anything moved: it goes, and the profile is left alone.
        std::fs::write(replacing_record(&remembered), "{\"aside").unwrap();
        finish_replacing(&remembered);
        assert!(!replacing_record(&remembered).exists());
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "old");
    }

    /// The accepted browser that can't take the name leaves the owner's profile at it, not out of sight under `refused/`.
    #[test]
    fn a_clean_browser_that_cant_take_the_name_gives_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let remembered = dir.path().join("site.example");
        std::fs::create_dir_all(&remembered).unwrap();
        std::fs::write(remembered.join("marker"), "old").unwrap();
        let gone = dir.path().join("never-there");

        replace_profile(&remembered.to_string_lossy(), &gone.to_string_lossy());
        assert_eq!(std::fs::read_to_string(remembered.join("marker")).unwrap(), "old");
        assert!(!replacing_record(&remembered).exists());
    }

    /// A throwaway goes when its walk's future is dropped: the only thing that still runs then is a destructor.
    #[test]
    fn a_throwaway_goes_with_a_walk_dropped_mid_way_and_stays_when_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (dropped, kept) = (dir.path().join("dropped"), dir.path().join("kept"));
        std::fs::create_dir_all(&dropped).unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        drop(Throwaway(Some(dropped.to_string_lossy().into_owned())));
        Throwaway(Some(kept.to_string_lossy().into_owned())).keep();
        assert!(!dropped.exists());
        assert!(kept.exists());
    }
}
