set -eu
path=$1
present=$2
expected_len=$3
text_len=$4
work=$(mktemp -d)
temp=
backup=
trap 'rm -rf -- "$work"; if [ -n "$temp" ]; then rm -f -- "$temp"; fi; if [ -n "$backup" ]; then rm -f -- "$backup"; fi' EXIT
# BusyBox head can read beyond its count from a pipe.
cat > "$work/input"
if [ "$(wc -c < "$work/input")" -ne "$((expected_len + text_len))" ]; then
    echo 'Incomplete file contents' >&2
    exit 1
fi
head -c "$expected_len" "$work/input" > "$work/expected"
tail -c "$text_len" "$work/input" > "$work/new"
stale() {
    echo 'The file changed outside Herdr. Reload before saving; your draft is still here.' >&2
    exit 1
}
# A sentinel preserves trailing newlines in literal Linux filenames.
parent=$(dirname -- "$path"; printf '.')
parent=${parent%.}
parent=${parent%?}
if [ "$present" = 0 ]; then
    if [ -e "$path" ] || [ -L "$path" ]; then stale; fi
    mkdir -p -- "$parent"
    (set -C; cat "$work/new" > "$path")
else
    cmp -s -- "$path" "$work/expected" || stale
    target=$(readlink -f -- "$path" && printf '.')
    target=${target%.}
    target=${target%?}
    parent=$(dirname -- "$target"; printf '.')
    parent=${parent%.}
    parent=${parent%?}
    temp=$(mktemp "$parent/.herdr-app-write.XXXXXX")
    cat "$work/new" > "$temp"
    if cp --version 2>/dev/null | grep -q 'GNU coreutils'; then
        metadata=$(stat -c '%u:%g:%a' -- "$target")
        # Explicit attributes make GNU cp report ACL and xattr copy failures.
        cp --attributes-only --preserve=mode,ownership,xattr -- "$target" "$temp"
        copied=$(stat -c '%u:%g:%a' -- "$temp")
        if [ "$metadata" != "$copied" ]; then
            uid=$(id -u)
            # An owner may edit the file even if they cannot assign its group.
            if [ "$uid" -eq 0 ] || [ "${metadata%%:*}" != "$uid" ] ||
                [ "${copied%%:*}" != "$uid" ] || [ "${metadata##*:}" != "${copied##*:}" ]; then
                echo 'Cannot preserve WSL file ownership or permissions' >&2
                exit 1
            fi
        fi
        cmp -s -- "$target" "$work/expected" || stale
        mv -fT -- "$temp" "$target"
    else
        # Keep the inode when cp cannot copy its metadata. Stage both versions
        # beside the file before the in-place write can truncate it.
        if [ ! -f "$target" ] || [ ! -w "$target" ]; then
            echo 'Cannot save in place: the WSL file is not a writable regular file' >&2
            exit 1
        fi
        mode=$(stat -c %a -- "$target")
        case "$mode" in
            [234567]???)
                echo 'Cannot preserve WSL set-user-ID or set-group-ID permissions in place' >&2
                exit 1;;
        esac
        backup=$(mktemp "$parent/.herdr-app-original.XXXXXX")
        cat "$work/expected" > "$backup"
        sync "$temp" "$backup" "$parent"
        cmp -s -- "$target" "$work/expected" || stale
        draft=$temp
        original=$backup
        temp=
        backup=
        if ! cat "$draft" > "$target" || ! sync "$target"; then
            printf 'Cannot save in place. Original contents: %s. Draft: %s\n' "$original" "$draft" >&2
            exit 1
        fi
        rm -f -- "$draft" "$original"
    fi
fi
