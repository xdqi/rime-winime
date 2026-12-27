#!/usr/bin/env bash
# Native settings for the 16.11.0.6387 TSF runtime. Use an idle, backed-up
# prefix owned by the dedicated service user and a private, local X11 display.
set -euo pipefail
umask 077
fail() { printf 'sogou-settings: %s\n' "$*" >&2; exit 1; }
[[ $# == 2 ]] || fail 'usage: sogou-settings.sh WINEPREFIX SETTINGS_DIR'
[[ $EUID != 0 ]] || fail 'run as the Wine prefix owner, not root'
prefix=$(realpath -e -- "$1")
tools=$(realpath -e -- "$2")
version=16.11.0.6387
manifest=$(realpath -e -- "$(dirname -- "$0")/../../../docs")/sogou-$version
runtime="drive_c/Program Files (x86)/SogouInput/$version"
[[ -O $prefix && -f $prefix/system.reg && -f $prefix/user.reg && -d $prefix/$runtime ]] || fail 'expected an existing 16.11 prefix owned by this user'
[[ $tools != "$prefix" && $tools != "$prefix/"* ]] || fail 'store the settings files outside the prefix'
[[ ! -e $prefix/$runtime/SGTool.exe && ! -e $prefix/$runtime/Config.cupf ]] || fail 'use the slim runtime, not an installed desktop copy'
[[ ${DISPLAY:-} =~ ^:([0-9]+)(\.[0-9]+)?$ ]] || fail 'set DISPLAY to a private local X11 display, e.g. :99'
socket=/tmp/.X11-unix/X${BASH_REMATCH[1]}
auth=${XAUTHORITY:-$HOME/.Xauthority}
[[ -S $socket && -r $auth ]] || fail 'a local X11 socket and readable Xauthority are required'
exec 9<"$prefix"
flock -n 9 || fail 'settings already running'
# A private /tmp can hide the service socket from wineserver -w. Use a
# dedicated account and refuse even a different active server for this UID.
if ps -u "$EUID" -o stat=,comm= | awk '$1 !~ /^Z/ && $2 ~ /^wineserver(64)?$/ {live=1} END {exit !live}'; then
    fail 'stop Wine for this account before changing settings'
fi
(cd "$prefix/drive_c" && sha256sum --strict --quiet -c "$manifest-runtime.sha256")
(cd "$tools" && sha256sum --strict --quiet -c "$manifest-settings.sha256")

# Keep the actual user profile writable. Only the program directory gets a
# disposable overlay: SGTool and its UI disappear even on abnormal exit.
user=$(id -un)
mounts=()
for path in /etc/{ld.so.cache,localtime,passwd,group,nsswitch.conf,hosts,fonts,alternatives,default,timezone} /opt/wine-staging; do
    [[ ! -e $path ]] || mounts+=(--ro-bind "$path" "$path")
done
bwrap --die-with-parent --new-session --unshare-all --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --symlink usr/sbin /sbin "${mounts[@]}" --dev /dev --proc /proc --tmpfs /tmp \
    --dir /run --dir "/home/$user" --bind "$prefix" /prefix \
    --overlay-src "$prefix/$runtime" --tmp-overlay "/prefix/$runtime" \
    --ro-bind "$tools/SGTool.exe" /tools/SGTool.exe --ro-bind "$tools/Config.cupf" /tools/Config.cupf \
    --ro-bind "$socket" "$socket" --ro-bind "$auth" /run/Xauthority \
    --setenv XAUTHORITY /run/Xauthority --setenv DISPLAY "$DISPLAY" \
    --setenv HOME "/home/$user" --setenv USER "$user" --setenv WINEPREFIX /prefix \
    --setenv PATH /opt/wine-staging/bin:/usr/bin --setenv WINEDEBUG -all \
    --setenv WINEDLLOVERRIDES 'mscoree,mshtml,winemenubuilder.exe,winedbg.exe=d' \
    --chdir /tmp -- bash -seu -- "$runtime" <<'SANDBOX'
export XDG_RUNTIME_DIR=/run/ime
mkdir -m 700 /run/ime
if ! LC_ALL=zh_CN.UTF-8 locale charmap 2>/dev/null | grep -qx UTF-8; then
    mkdir /tmp/locale
    localedef --no-archive -i zh_CN -f UTF-8 /tmp/locale/zh_CN.UTF-8
    export LOCPATH=/tmp/locale
fi
cp /tools/{SGTool.exe,Config.cupf} "/prefix/$1/"
env LC_ALL=zh_CN.UTF-8 LANG=zh_CN.UTF-8 wine \
    'C:\Program Files (x86)\SogouInput\16.11.0.6387\SGTool.exe' --appid=config </dev/null
wineserver -w
SANDBOX
