#!/usr/bin/env bash
# Install sequential Script Merger Remastered Rust-port batch patches.
# Default: apply batch 023 through the highest numbered .patch in BATCH_DIR.

set -Eeuo pipefail

PREFIX='Script-Merger-Remastered-rust-port-batch'
DEFAULT_FROM=23
START_BATCH=$DEFAULT_FROM
END_BATCH=''
BATCH_DIR_ARG=''
BACKUP_BRANCH=''
ROLLBACK_ACTIVE=0
APPLIED=0
SKIPPED=0

usage() {
  cat <<'USAGE'
Usage:
  ./install-batches.sh [options]

Options:
  --from N           First batch number (default: 23)
  --to N             Last batch number (default: highest .patch found)
  --batches-dir DIR  Directory containing the batch .patch files (default: repo root)
  -h, --help         Show this help

Examples:
  ./install-batches.sh
  ./install-batches.sh --from 23 --to 38
  ./install-batches.sh --from 2 --to 38

Only incremental .patch files are applied. ZIP archives are left untouched.
The patches are applied in numeric order and left staged for review/commit.
USAGE
}

fail() {
  printf 'ERROR: %s\n' "$*" >&2
  exit 1
}

while (($#)); do
  case "$1" in
    --from)
      (($# >= 2)) || fail '--from requires a number'
      START_BATCH=$2
      shift 2
      ;;
    --to)
      (($# >= 2)) || fail '--to requires a number'
      END_BATCH=$2
      shift 2
      ;;
    --batches-dir)
      (($# >= 2)) || fail '--batches-dir requires a directory'
      BATCH_DIR_ARG=$2
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "unknown option: $1 (use --help)"
      ;;
  esac
done

[[ "$START_BATCH" =~ ^[0-9]{1,3}$ ]] || fail "invalid --from value: $START_BATCH"
START_BATCH=$((10#$START_BATCH))
((START_BATCH >= 1 && START_BATCH <= 999)) || fail '--from must be between 1 and 999'

if [[ -n "$END_BATCH" ]]; then
  [[ "$END_BATCH" =~ ^[0-9]{1,3}$ ]] || fail "invalid --to value: $END_BATCH"
  END_BATCH=$((10#$END_BATCH))
  ((END_BATCH >= START_BATCH && END_BATCH <= 999)) || fail '--to must be >= --from and <= 999'
fi

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel 2>/dev/null)" \
  || fail "could not locate a Git repository from $SCRIPT_DIR; place this script inside the repository"

if [[ -n "$BATCH_DIR_ARG" ]]; then
  [[ -d "$BATCH_DIR_ARG" ]] || fail "batch directory does not exist: $BATCH_DIR_ARG"
  BATCH_DIR="$(cd -- "$BATCH_DIR_ARG" && pwd -P)"
else
  BATCH_DIR="$REPO_ROOT"
fi

 git -C "$REPO_ROOT" rev-parse --verify HEAD >/dev/null 2>&1 \
  || fail 'repository has no HEAD commit yet'

# Do not risk mixing batch patches with unrelated tracked edits.
if ! git -C "$REPO_ROOT" diff --quiet; then
  fail 'working tree has tracked, unstaged changes; commit or stash them before installing batches'
fi
if ! git -C "$REPO_ROOT" diff --cached --quiet; then
  fail 'Git index has staged changes; commit or unstage them before installing batches'
fi

# Determine the highest available batch number when --to was not supplied.
if [[ -z "$END_BATCH" ]]; then
  highest=0
  shopt -s nullglob
  for candidate in "$BATCH_DIR"/"$PREFIX"-*.patch; do
    filename=${candidate##*/}
    number=${filename#"$PREFIX"-}
    number=${number%.patch}
    [[ "$number" =~ ^[0-9]{3}$ ]] || continue
    value=$((10#$number))
    ((value > highest)) && highest=$value
  done
  ((highest > 0)) || fail "no batch .patch files found in $BATCH_DIR"
  END_BATCH=$highest
fi

printf 'Repository : %s\n' "$REPO_ROOT"
printf 'Batch files: %s\n' "$BATCH_DIR"
printf 'Range      : %03d..%03d\n\n' "$START_BATCH" "$END_BATCH"

rollback_on_error() {
  local status=$?
  if ((status != 0 && ROLLBACK_ACTIVE == 1)); then
    printf '\nInstallation failed. Restoring tracked files to %s...\n' "$BACKUP_BRANCH" >&2
    if git -C "$REPO_ROOT" reset --hard "$BACKUP_BRANCH"; then
      printf 'Rollback completed. Batch changes were removed.\n' >&2
    else
      printf 'Rollback failed. Restore manually with: git reset --hard %s\n' "$BACKUP_BRANCH" >&2
    fi
  fi
  return "$status"
}
trap rollback_on_error EXIT
trap 'exit 130' INT TERM

for ((batch=START_BATCH; batch<=END_BATCH; batch++)); do
  printf -v batch_id '%03d' "$batch"
  patch="$BATCH_DIR/$PREFIX-$batch_id.patch"

  [[ -f "$patch" ]] || fail "missing batch patch: $patch"

  # A reverse check identifies a patch already present in the current HEAD.
  if git -C "$REPO_ROOT" apply --reverse --check "$patch" >/dev/null 2>&1; then
    printf '[SKIP] batch %s is already applied\n' "$batch_id"
    SKIPPED=$((SKIPPED + 1))
    continue
  fi

  if ! git -C "$REPO_ROOT" apply --check --index "$patch"; then
    fail "batch $batch_id cannot be applied cleanly; check that batches are in order and match this repository baseline"
  fi

  if ((ROLLBACK_ACTIVE == 0)); then
    BACKUP_BRANCH="backup/pre-batch-install-$(date +%Y%m%d-%H%M%S)-$$"
    git -C "$REPO_ROOT" branch "$BACKUP_BRANCH" HEAD
    ROLLBACK_ACTIVE=1
    printf '\nBackup branch: %s\n' "$BACKUP_BRANCH"
  fi

  printf '[APPLY] batch %s\n' "$batch_id"
  git -C "$REPO_ROOT" apply --index --whitespace=nowarn "$patch"
  APPLIED=$((APPLIED + 1))
done

if ((APPLIED == 0)); then
  printf '\nNo new patches were needed. Already applied: %d.\n' "$SKIPPED"
  exit 0
fi

printf '\nRunning patch whitespace validation...\n'
git -C "$REPO_ROOT" diff --cached --check

# Run the repository's lightweight consistency checks when present.
for checker in \
  scripts/verify-csharp-reference.py \
  scripts/verify-port-mappings.py \
  scripts/verify-batch-041.py \
  scripts/verify-batch-042.py \
  scripts/verify-batch-043.py \
  scripts/verify-batch-044.py \
  scripts/verify-batch-045.py \
  scripts/verify-batch-046.py \
  scripts/verify-batch-047.py \
  scripts/verify-batch-048.py \
  scripts/verify-batch-049.py \
  scripts/verify-batch-050.py \
  scripts/verify-batch-051.py \
  scripts/verify-batch-052.py \
  scripts/verify-batch-053.py \
  scripts/verify-batch-054.py \
  scripts/verify-batch-055.py \
  scripts/verify-batch-056.py \
  scripts/verify-batch-057.py \
  scripts/verify-batch-058.py \
  scripts/verify-batch-059.py \
  scripts/verify-batch-060.py \
  scripts/verify-batch-061.py \
  scripts/verify-batch-062.py \
  scripts/verify-batch-063.py \
  scripts/verify-batch-064.py \
  scripts/verify-batch-065.py \
  scripts/verify-batch-066.py \
  scripts/verify-batch-067.py \
  scripts/verify-batch-068.py \
  scripts/verify-batch-069.py \
  scripts/verify-batch-070.py \
  scripts/verify-batch-071.py \
  scripts/verify-batch-072.py \
  scripts/verify-batch-073.py \
  scripts/verify-batch-074.py \
  scripts/verify-batch-075.py \
  scripts/verify-batch-076.py \
  scripts/verify-batch-077.py \
  scripts/verify-batch-078.py \
  scripts/verify-batch-079.py \
  scripts/verify-batch-080.py \
  scripts/verify-batch-081.py \
  scripts/verify-batch-082.py \
  scripts/verify-batch-083.py \
  scripts/verify-batch-084.py \
  scripts/verify-batch-085.py \
  scripts/verify-batch-086.py \
  scripts/verify-batch-087.py \
  scripts/verify-batch-088.py \
  scripts/verify-batch-089.py \
  scripts/verify-batch-090.py \
  scripts/verify-batch-091.py \
  scripts/verify-batch-092.py \
  scripts/verify-batch-093.py \
  scripts/verify-batch-094.py \
  scripts/verify-batch-095.py \
  scripts/verify-batch-096.py \
  scripts/verify-batch-097.py \
  scripts/verify-batch-098.py \
  scripts/verify-batch-099.py \
  scripts/verify-batch-100.py \
  scripts/verify-batch-101.py \
  scripts/verify-batch-102.py \
  scripts/verify-batch-103.py \
  scripts/verify-batch-104.py \
  scripts/verify-batch-105.py \
  scripts/verify-batch-106.py \
  scripts/verify-batch-107.py \
  scripts/verify-batch-108.py \
  scripts/verify-batch-109.py \
  scripts/verify-batch-110.py \
  scripts/verify-batch-111.py \
  scripts/verify-batch-112.py \
  scripts/verify-batch-113.py \
  scripts/verify-batch-114.py \
  scripts/verify-batch-115.py \
  scripts/verify-batch-116.py \
  scripts/verify-batch-117.py \
  scripts/verify-batch-118.py \
  scripts/verify-batch-119.py \
  scripts/verify-batch-120.py \
  scripts/verify-batch-121.py \
  scripts/verify-batch-122.py \
  scripts/verify-batch-123.py \
  scripts/verify-batch-124.py \
  scripts/verify-batch-125.py \
  scripts/verify-batch-126.py \
  scripts/verify-batch-127.py \
  scripts/verify-batch-128.py \
  scripts/verify-batch-129.py
do
  checker_path="$REPO_ROOT/$checker"
  if [[ -f "$checker_path" ]]; then
    command -v python3 >/dev/null 2>&1 || fail "python3 is required to run $checker"
    printf '\nRunning %s...\n' "$checker"
    python3 "$checker_path"
  fi
done

ROLLBACK_ACTIVE=0
printf '\nInstallation complete. Applied: %d; already present: %d.\n' "$APPLIED" "$SKIPPED"
printf 'Changes are staged. Review them with: git diff --cached\n'
printf 'Commit when ready with: git commit -m "Install Rust port batches %03d-%03d"\n' "$START_BATCH" "$END_BATCH"
if [[ -n "$BACKUP_BRANCH" ]]; then
  printf 'Backup branch retained: %s\n' "$BACKUP_BRANCH"
fi
printf '\nOptional Rust checks:\n'
printf '  cargo fmt --all -- --check\n'
printf '  cargo check --workspace --all-targets\n'
printf '  cargo test --workspace --no-fail-fast\n'
