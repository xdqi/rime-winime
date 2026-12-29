#!/usr/bin/env bash
# Local x86 IMM only. Never install over a prefix or run a service from this helper.
set -euo pipefail
umask 077
fail() { printf 'qqpinyin: %s\n' "$*" >&2; exit 1; }
usage() { fail 'usage: qqpinyin.sh create INSTALLER NEW_DIR | settings DIR'; }
[[ $EUID != 0 ]] || fail 'run as the dedicated Wine user, not root'
version=6.6.6304.400
installer_hash=46b588c34945e9a46e43758cd0689811c88c0c1ce6428fcfd4186d470694db89
program="Program Files/Tencent/QQPinyin/$version"
manifest=$(realpath -e -- "$(dirname -- "$(realpath -e -- "$0")")/../../../docs")/qqpinyin-$version
mounts=(--ro-bind "$manifest-runtime.sha256" /runtime.sha256
        --ro-bind "$manifest-settings.sha256" /settings.sha256)
case ${1:-} in
    create)
        [[ $# == 3 ]] || usage
        installer=$(realpath -e -- "$2")
        [[ -f $installer && $(sha256sum < "$installer") == "$installer_hash  -" ]] || fail 'wrong installer'
        # mkdir, not mkdir -p: an existing destination must never be reused.
        mkdir -m 700 -- "$3"
        dir=$(realpath -e -- "$3")
        mkdir -- "$dir/prefix" "$dir/settings"
        mounts+=(--ro-bind "$installer" /setup.exe --bind "$dir/settings" /settings)
        ;;
    settings)
        [[ $# == 2 ]] || usage
        dir=$(realpath -e -- "$2")
        prefix=$dir/prefix
        runtime=$prefix/drive_c/$program
        [[ -O $prefix && -f $prefix/user.reg && -f $prefix/system.reg && -d $runtime &&
           $(realpath -e -- "$runtime") == "$runtime" && ! -L $dir/settings ]] || fail 'expected an owned QQ slim package'
        [[ -f $dir/.qqpinyin-ready && ! -L $dir/.qqpinyin-ready ]] &&
            grep -Fxq "$version" "$dir/.qqpinyin-ready" || fail 'incomplete QQ package'
        grep -qx '#arch=win32' "$prefix/system.reg" || fail 'expected a win32 prefix'
        for file in QQPYConfig.exe qqpyconfig.cupf; do
            [[ -f $dir/settings/$file && ! -L $dir/settings/$file ]] || fail "expected a regular $file"
            mounts+=(--ro-bind "$dir/settings/$file" "/settings/$file")
        done
        exec 9<"$prefix"
        flock -n 9 || fail 'settings already running'
        # The private /tmp below cannot see an existing service socket.
        processes=$(ps -u "$EUID" -o stat=,comm=)
        if awk '$1 !~ /^Z/ && $2 ~ /^wineserver(64)?$/ {live=1} END {exit !live}' <<<"$processes"; then
            fail 'stop Wine for this account before changing settings'
        fi
        [[ ${DISPLAY:-} =~ ^:([0-9]+)(\.[0-9]+)?$ ]] || fail 'use a private local X11 display'
        socket=/tmp/.X11-unix/X${BASH_REMATCH[1]}
        auth=${XAUTHORITY:-$HOME/.Xauthority}
        [[ -S $socket && -f $auth && -r $auth ]] || fail 'missing X11 socket or authorization file'
        mounts+=(--overlay-src "$runtime" --tmp-overlay "/prefix/drive_c/$program"
                 --ro-bind "$socket" "$socket"
                 --ro-bind "$auth" /run/Xauthority --setenv XAUTHORITY /run/Xauthority --setenv DISPLAY "$DISPLAY")
        ;;
    *) usage ;;
esac

for path in /etc/{ld.so.cache,localtime,passwd,group,nsswitch.conf,hosts,fonts,alternatives,default,timezone} /opt/wine-staging; do
    [[ ! -e $path ]] || mounts+=(--ro-bind "$path" "$path")
done
user=$(id -un)
bwrap --die-with-parent --new-session --unshare-all --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/sbin /sbin \
    --symlink usr/lib /lib --symlink usr/lib32 /lib32 --symlink usr/lib64 /lib64 \
    --dev /dev --proc /proc --tmpfs /tmp --dir /run --dir "/home/$user" \
    --bind "$dir/prefix" /prefix "${mounts[@]}" --chdir /tmp \
    --setenv HOME "/home/$user" --setenv USER "$user" --setenv WINEPREFIX /prefix --setenv WINEARCH win32 \
    --setenv PATH /opt/wine-staging/bin:/usr/bin --setenv WINEDEBUG -all \
    --setenv WINEDLLOVERRIDES 'mscoree,mshtml,winemenubuilder.exe,winedbg.exe=d' \
    -- bash -seu -- "$1" "$version" "$program" "$installer_hash" <<'SANDBOX'
set -o pipefail
export XDG_RUNTIME_DIR=/run/ime LOCPATH=/tmp/locale
mkdir -m 700 "$XDG_RUNTIME_DIR" "$LOCPATH"
localedef --no-archive -i zh_CN -f UTF-8 "$LOCPATH/zh_CN.UTF-8"
export LANG=zh_CN.UTF-8 LC_ALL=zh_CN.UTF-8
cdroot=/prefix/drive_c
runtime=$cdroot/$3

if [[ $1 == create ]]; then
    printf '%s  /setup.exe\n' "$4" | sha256sum --check --strict --quiet
    mkdir /tmp/extracted
    7z x -y -o/tmp/extracted /setup.exe '$_35_/*' </dev/null >/dev/null
    src='/tmp/extracted/$_35_'
    wineboot -u </dev/null
    # The unversioned system image is NOT the top-level QQPinyin.ime.
    while IFS= read -r line; do
        path=${line:66}
        case $path in
            windows/system32/QQPinyin.ime) from=pureIME/QQPinyin.ime ;;
            "$3/"*) from=${path#"$3/"} ;;
            *) echo 'unexpected QQ runtime path' >&2; exit 1 ;;
        esac
        install -Dm 600 -- "$src/$from" "$cdroot/$path"
    done < /runtime.sha256
    install -m 600 "$src/QQPYConfig.exe" "$src/qqpyconfig.cupf" /settings/
fi

# Verify Wine's mapping inside its mount namespace before invoking the UI.
[[ $(realpath -e /prefix/dosdevices/c:) == "$cdroot" ]] || { echo 'unexpected C: mapping' >&2; exit 1; }
# Reject extra program files as well as missing or modified ones. Keep the
# profile outside this check: it must be writable across settings sessions.
(cd "$cdroot" && sha256sum --check --strict --quiet /runtime.sha256)
(cd /settings && sha256sum --check --strict --quiet /settings.sha256)
(cd "$cdroot" && find "$3" ! -type d -print | LC_ALL=C sort) > /tmp/actual
cut -c67- /runtime.sha256 | grep -v '^windows/system32/QQPinyin\.ime$' | cmp - /tmp/actual
if [[ $1 == create ]]; then
    key='HKLM\Software\Tencent\QQPinyin'
    wine reg add "$key" /v InstallDir /t REG_SZ /d 'C:\Program Files\Tencent\QQPinyin' /f </dev/null >/dev/null
    wine reg add "$key" /v Version /t REG_SZ /d "$2" /f </dev/null >/dev/null
else
    # Only this version directory has a temporary upper layer.
    install -m 600 /settings/{QQPYConfig.exe,qqpyconfig.cupf} "$runtime/"
    wine "C:\\Program Files\\Tencent\\QQPinyin\\$2\\QQPYConfig.exe" </dev/null
fi
timeout 20s wineserver -w
SANDBOX
if [[ $1 == create ]]; then
    printf '%s\n' "$version" > "$dir/.qqpinyin-ready"
fi
printf 'qqpinyin: %s complete: %s\n' "$1" "$dir"
