// This file is part of the uutils coreutils package.
//
// For the full copyright and license information, please view the LICENSE
// file that was distributed with this source code.

// spell-checker:ignore SUBST

//! Windows backend of `df`: volume usage probes, path resolution and the `-i` notice.

use std::ffi::OsString;
use std::path::Path;

use cash_win32::volumes::{Answer, Mount};
use clap::ArgMatches;
use uucore::error::UResult;
use uucore::fsext::{FsUsage, MountInfo};

use crate::df::MESSAGES;
use crate::df::OPT_INODES;
use crate::df::filesystem::{Filesystem, FsError};
use crate::messages::translate;

/// Windows has no call to flush every filesystem for `--sync`.
pub(crate) const fn sync() {}

/// The filesystem at `mount` as it described itself, `None` if it gave no size.
///
/// cash: made of what `cash_win32::volumes` was told, where uucore's `MountInfo` and
/// `FsUsage` ask the drive themselves, however long it takes.
pub(crate) fn filesystem_from_answer(
    mount: &Mount,
    answer: Answer,
    file: Option<OsString>,
) -> Option<Filesystem> {
    let space = answer.space?;
    let (dev_id, fs_type) = answer.volume.map_or_else(
        || (mount.source.clone(), String::new()),
        |(serial, fs_type)| (serial.to_string(), fs_type),
    );
    let blocksize = space.cluster.max(1);
    Some(Filesystem {
        file,
        mount_info: MountInfo {
            dev_id,
            dev_name: mount.source.clone(),
            fs_type,
            mount_root: OsString::new(),
            mount_dir: mount.root.clone(),
            mount_option: String::new(),
            remote: mount.remote,
            dummy: false,
        },
        usage: FsUsage {
            blocksize,
            blocks: space.total / blocksize,
            bfree: space.free / blocksize,
            bavail: space.available / blocksize,
            bavail_top_bit_set: false,
            files: 0,
            ffree: 0,
        },
    })
}

/// Find and create the filesystem that contains `path`: the mount with the
/// longest directory prefixing it, or, when the mount table does not list it
/// (UNC paths, unreadable table), the volume root the OS reports for it.
///
/// cash: only that one is asked, for as long as it takes.
pub(crate) fn filesystem_for_path<P>(mounts: &[Mount], path: P) -> Result<Filesystem, FsError>
where
    P: AsRef<Path>,
{
    let path = path.as_ref();
    let file = path.as_os_str().to_owned();
    // Not `canonicalize`: it resolves SUBST drives and junctions away and
    // yields `\\?\` prefixes that never match a mount directory.
    let absolute = std::path::absolute(path).map_err(|_| FsError::InvalidPath)?;
    absolute.metadata().map_err(|_| FsError::InvalidPath)?;
    let longest = mounts
        .iter()
        .filter(|m| absolute.starts_with(&m.root))
        .max_by_key(|m| m.root.len());
    let mount = if let Some(mount) = longest {
        mount.clone()
    } else {
        let root = uucore::fs::volume_path_name(&absolute).map_err(|_| FsError::MountMissing)?;
        Mount::at(root.into_os_string())
    };
    let answer = cash_win32::volumes::ask(&mount.root);
    filesystem_from_answer(&mount, answer, Some(file)).ok_or(FsError::MountMissing)
}

/// `-i` is not supported: say so and stop successfully.
pub(crate) fn maybe_unsupported_options(matches: &ArgMatches) -> Option<UResult<()>> {
    if matches.get_flag(OPT_INODES) {
        println!(
            "{}",
            translate!("df-error-inodes-not-supported-windows", "program" => "df")
        );
        return Some(Ok(()));
    }
    None
}
