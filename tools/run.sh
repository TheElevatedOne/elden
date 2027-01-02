#!/usr/bin/env bash
# Test rig. Runs a private copy of Elden Ring without touching the installed game, the real prefix, the real save or
# the desktop: the game gets its own directory (a reflink copy), its own prefix with a copy of the save, no sound
# device, no network, a controller that only exists inside it, and an offscreen gamescope. The probe (tools/probe)
# does what it is told and measures.
#
#   tools/run.sh setup [--refresh]     copy the game, the save and the settings
#   tools/run.sh start [options]       start the game
#   tools/run.sh x "COMMAND"           one command for the probe, prints its answer ("load", "state", "warp 100", ...)
#   tools/run.sh shot FILE.png         screenshot of the game
#   tools/run.sh perf SECONDS NAME     profile of the running game with call stacks, for tools/perf-tree.py NAME (MAIN=1: only
#                                      the main thread; HZ=1999: samples per second)
#   tools/run.sh perf SECONDS [NAME]   Linux perf profile of the running game -> .rig/out/perf-NAME.data
#   tools/run.sh stop                  stop the game and keep its logs under .rig/runs/<time>-<label>/
#   tools/run.sh status | pid | log [LINES]
#
# Options of start:
#   --mods none|user|new|"a b c"   the player's current mods, ours, nothing but the probe, or DLLs by name (from mods/,
#                                  ours from the build) or by absolute path
#   --gfx KEY=VALUE                entry of the game's GraphicsConfig.xml; can be repeated
#   --env K=V                      environment variable for the game; can be repeated
#   --package DIR                  game files that replace the game's own; can be repeated
#   --prop NAME=VALUE              one of the engine's own settings (Draw.HiResTexEnable=1); can be repeated
#   --size WxH, --hz N, --label NAME, --load (wait until the save is loaded)
#   --cpu                          draw with the processor, away from the graphics card: seconds per frame, for checks
#   --blank                        the same without the world, only the menus: the game's own work runs at full speed
#   --measure                      leave the file cache alone, for runs whose frame times count
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
RIG=${ELDEN_RIG:-$ROOT/.rig}
GAME=${GAME_DIR:-$HOME/games/elden-ring}
REAL_PREFIX=${ELDEN_PREFIX:-$HOME/games/.prefix/elden-ring}
PROTON=${ELDEN_PROTON:-$HOME/games/.proton/GE-Proton11_11}
DATA=drive_c/users/steamuser/AppData/Roaming/EldenRing
OUT=$RIG/out
IO=$RIG/io

die() { echo "run.sh: $*" >&2; exit 1; }

setup() {
    mkdir -p "$RIG" "$OUT" "$IO"
    if [ "${1:-}" = --refresh ] || ! cmp -s "$GAME/eldenring.exe" "$RIG/game/eldenring.exe"; then
        echo "copying the game"
        rm -rf "${RIG:?}/game"
        mkdir -p "$RIG/game/me3"
        # Reflinks: the copy takes no space, and nothing written here reaches the installed game.
        local f
        for f in "$GAME"/*; do
            case ${f##*/} in me3 | elden) ;; *) cp -a --reflink=always "$f" "$RIG/game/" ;; esac
        done
        cp -a --reflink=always "$GAME/me3/bin" "$RIG/game/me3/"
    fi
    if [ "${1:-}" = --refresh ] || [ ! -d "$RIG/snapshot" ]; then
        rm -rf "${RIG:?}/snapshot"
        cp -a "$REAL_PREFIX/$DATA" "$RIG/snapshot"
    fi
}

# Wine without the services that give it the computer's own controllers.
prepare_prefix() {
    [ -f "$RIG/pfx/ready" ] && return
    echo "creating the prefix"
    mkdir -p "$RIG/pfx"
    WINEPREFIX=$RIG/pfx GAMEID=0 STORE=none PROTONPATH=$PROTON UMU_RUNTIME_UPDATE=0 SteamAppId=0 SteamGameId=0 \
        umu-run reg add 'HKLM\System\CurrentControlSet\Services\winebus' /v Start /t REG_DWORD /d 4 /f > "$RIG/prefix.log" 2>&1
    WINEPREFIX=$RIG/pfx "$PROTON/files/bin/wineserver" -k 2>/dev/null || true
    sleep 2
    touch "$RIG/pfx/ready"
}

# The save and the settings are put back before every run, so each starts from the same place.
prepare_save() {
    local width=$1 height=$2; shift 2
    rm -rf "${RIG:?}/pfx/$DATA"
    mkdir -p "$(dirname "$RIG/pfx/$DATA")"
    cp -a "$RIG/snapshot" "$RIG/pfx/$DATA"
    python3 -I - "$RIG/pfx/$DATA/GraphicsConfig.xml" "$width" "$height" "$@" <<'PY'
import re, sys
path, width, height, *sets = sys.argv[1:]
raw = open(path, "rb").read()
bom = raw[:2] == b"\xff\xfe"
text = raw.decode("utf-16" if bom else "utf-16-le" if raw[1] == 0 else "utf-8")
def put(key, value):
    global text
    text, n = re.subn(r"(<%s>)[^<]*" % re.escape(key), lambda m: m.group(1) + value, text)
    if not n: sys.exit("run.sh: no graphics setting " + key)
for kind in ("WindowScreen", "FullScreen", "BorderlessScreen"):
    put("Resolution-%sWidth" % kind, width); put("Resolution-%sHeight" % kind, height)
put("ScreenMode", "BORDERLESS")
for s in sets: put(*s.split("=", 1))
open(path, "wb").write(text.encode("utf-16" if bom else "utf-16-le" if raw[1] == 0 else "utf-8"))
PY
}

# One [[natives]] entry of the me3 profile.
native() { printf '\n[[natives]]\npath = "%s"\n%s' "$1" "${2:-}"; }

# The profile: the probe, then the wanted mods. Paths are relative to .rig/game/me3.
write_profile() {
    local mods=$1 profile=$RIG/game/me3/run.me3 m; shift
    rm -rf "${RIG:?}/game/elden" "$RIG/game/probe"
    mkdir -p "$RIG/game/probe"
    # The limit of UnlockTheFps, only in the copy: far above what the display shows, so that every gain can be seen.
    local fps="$RIG/game/mods/UnlockTheFps/config.ini"
    [ ! -f "$fps" ] || sed -i -E "s/^(limit *= *).*/\\1${ELDEN_FPS:-500}/" "$fps"
    # ELDEN_PROBE_BUILD=release takes the probe that `make build` made.
    cp "$ROOT/target/x86_64-pc-windows-gnu/${ELDEN_PROBE_BUILD:-rig}/probe.dll" "$RIG/game/probe/" || die "no probe; make rig"
    {
        printf 'profileVersion = "v1"\n\n[[supports]]\ngame = "eldenring"\n'
        for m in ${PACKAGES[@]+"${PACKAGES[@]}"}; do
            printf '\n[[package]]\nid = "%s"\npath = "%s"\n' "$(basename "$m")" "$(realpath --relative-to="$RIG/game/me3" "$m")"
        done
        native ../probe/probe.dll
        case $mods in
            none) native ../mods/SkipTheIntro.dll ;;
            user) sed -n '/^\[\[natives\]\]/,$p' "$GAME/me3/elden-ring.me3" ;;
            new)
                cp -a "$GAME/elden" "$RIG/game/"
                # The installed set, but with the newest build of our own mods.
                [ -z "${ELDEN_BUILD:-}" ] || cp "$ROOT/target/x86_64-pc-windows-gnu/$ELDEN_BUILD"/ER{PF,QL,SF}.dll "$RIG/game/elden/"
                sed -n '/^\[\[natives\]\]/,$p' "$GAME/me3/elden-mods.me3" ;;
            *) for m in $mods; do
                   case $m in
                       # One of ours, by name: the newest test build with fresh settings.
                       ERPF | ERQL | ERSF)
                           mkdir -p "$RIG/game/elden"
                           cp "$ROOT/target/x86_64-pc-windows-gnu/${ELDEN_BUILD:-rig}/$m.dll" "$RIG/game/elden/"
                           [ -d "$ROOT/$m/files" ] && cp -a "$ROOT/$m/files/." "$RIG/game/elden/"
                           [ "$m" = ERQL ] && cp "$ROOT"/.tools/ffx/Kits/FidelityFX/signedbin/*.dll "$ROOT"/.tools/dxc-win/dxcompiler.dll "$RIG/game/elden/"
                           [ -f "$RIG/config/$m.toml" ] && cp "$RIG/config/$m.toml" "$RIG/game/elden/"
                           # ERSF wants to be there before the game makes its first lock.
                           native "../elden/$m.dll" "$([ "$m" = ERSF ] && [ -z "${ELDEN_LATE:-}" ] && echo 'load_early = true')" ;;
                       # A DLL by its path, as someone has it who unpacked a release.
                       /*.dll) native "$(realpath --relative-to="$RIG/game/me3" "$m")" "$([ "${m##*/}" = ERSF.dll ] && [ -z "${ELDEN_LATE:-}" ] && echo 'load_early = true')" ;;
                       *) native "../mods/$m.dll" ;;
                   esac
               done ;;
        esac
        if [ $# -gt 0 ]; then
            printf '\n[debug_properties]\n'
            for m in "$@"; do printf '"%s" = %s\n' "${m%%=*}" "${m#*=}"; done
        fi
    } > "$profile"
}

PACKAGES=()
# A Vulkan driver that draws with the processor (Mesa's lavapipe), for `--cpu`.
LAVAPIPE=${ELDEN_LAVAPIPE:-$ROOT/.tools/lavapipe/lvp.json}
start() {
    away >&2 || die "somebody uses the computer, the game stays off"
    local mods=none width=1920 height=1080 refresh=1000 label=run load= measure= args= cpu= alone=
    local -a env=() gfx=() props=()
    while [ $# -gt 0 ]; do
        case $1 in
            --mods) mods=$2; shift ;;
            --gfx) gfx+=("$2"); shift ;;
            --env) env+=("$2"); shift ;;
            --package) PACKAGES+=("$2"); shift ;;
            --prop) props+=("$2"); shift ;;
            --size) width=${2%x*}; height=${2#*x}; shift ;;
            --hz) refresh=$2; shift ;;
            --label) label=$2; shift ;;
            --args) args=$2; shift ;;
            --load) load=1 ;;
            --measure) measure=1 ;;
            --cpu) cpu=1 ;;
            --blank) cpu=1; env+=("ELDEN_BLANK=1") ;;
            *) die "unknown option $1" ;;
        esac
        shift
    done
    if [ -f "$RIG/run.pid" ]; then game_pid > /dev/null && die "a run is active; tools/run.sh stop"; stop > /dev/null; fi
    setup
    prepare_prefix
    prepare_save "$width" "$height" "${gfx[@]}"
    write_profile "$mods" "${props[@]}"
    rm -rf "${IO:?}"; mkdir -p "$IO"
    rm -f "$OUT"/display "$RIG/sound-guard.txt" "$RIG/game"/me3/*.log

    local profile="Z:$RIG/game/me3/run.me3" exe="Z:$RIG/game/eldenring.exe" pair
    {
        echo '#!/usr/bin/env bash'
        echo "export WINEPREFIX='$RIG/pfx' GAMEID=0 STORE=none PROTONPATH='$PROTON' UMU_RUNTIME_UPDATE=0"
        # No Steam: the test must not show the account in the game or earn achievements.
        echo "export SteamAppId=0 SteamGameId=0"
        # No sound driver, so the game has no sound device at all.
        echo "export WINEDLLOVERRIDES='dinput8=${ELDEN_EML:+n,}b;winepulse.drv,winealsa.drv,wineoss.drv=d'"
        echo "export ELDEN_PROBE='Z:$IO' ME3_CONSOLE_LOG_LEVEL=info ME3_FILE_LOG_LEVEL=debug"
        if [ -n "$cpu" ]; then
            # The processor draws, and for the game there is no graphics card: whatever it does, it can't hang it.
            echo "export VK_DRIVER_FILES='$LAVAPIPE' VK_ICD_FILENAMES='$LAVAPIPE' ENABLE_GAMESCOPE_WSI=0 LP_NUM_THREADS=14"
            mkdir -p "$RIG/cpu-cache"; echo "export VKD3D_SHADER_CACHE_PATH='$RIG/cpu-cache' MESA_SHADER_CACHE_DIR='$RIG/cpu-cache'"
            # The driver keeps all shaders in memory, which many heaps of its own per thread would make far more.
            # Now and then this driver is taken for one without feature level 12_0, and the game then goes on without a device.
            echo "export VKD3D_FEATURE_LEVEL=12_0 ELDEN_SLOW=1 MALLOC_ARENA_MAX=3 MALLOC_TRIM_THRESHOLD_=262144 MALLOC_MMAP_THRESHOLD_=262144"
            echo "echo 15 > /proc/self/autogroup; renice -n 15 \$\$ > /dev/null"
            alone="bwrap --dev-bind / / --tmpfs /dev/dri"
        fi
        for pair in "${env[@]}"; do echo "export ${pair%%=*}='${pair#*=}'"; done
        echo "echo \"\${DISPLAY:-} \${GAMESCOPE_WAYLAND_DISPLAY:-}\" > '$OUT/display'"
        echo "cd '$RIG/game'"
        # No network: a namespace of its own, with nothing in it but itself.
        echo "exec unshare --user --map-current-user --net $alone umu-run '$RIG/game/me3/bin/me3.exe' launch --game eldenring --skip-steam-init" \
            "--exe '${exe//\//\\}' -p '${profile//\//\\}' ${args:+-- $args}"
    } > "$RIG/launch.sh"
    chmod +x "$RIG/launch.sh"
    printf 'label=%s\nstarted=%s\n' "$label" "$(date +%Y%m%d-%H%M%S)" > "$RIG/run.info"
    setsid gamescope --backend headless -W "$width" -H "$height" -w "$width" -h "$height" -r "$refresh" -- \
        "$RIG/launch.sh" > "$OUT/gamescope.log" 2>&1 &
    echo $! > "$RIG/run.pid"
    guard_sound > /dev/null 2>&1 &
    if [ -z "$measure" ]; then keep_cache_small > /dev/null 2>&1 & fi
    leave_when_wanted > /dev/null 2>&1 &
    [ -n "$load" ] && { sleep 5; tell "load" 240; }
    return 0
}

# The game process of this rig (not one the user may be playing).
game_pid() {
    local p
    for p in $(pgrep -x eldenring.exe || true); do
        if grep -qz "^WINEPREFIX=$RIG/pfx" "/proc/$p/environ" 2>/dev/null; then echo "$p"; return 0; fi
    done
    return 1
}

# tell COMMAND [SECONDS]: hands a command to the probe and prints the answer.
tell() {
    local id limit=${2:-600} i seen=
    id=$(date +%s%N)
    printf '%s %s\n' "$id" "$1" > "$IO/cmd.tmp"
    mv "$IO/cmd.tmp" "$IO/cmd"
    for ((i = 0; i < limit * 10; i++)); do
        if grep -q "^$id done" "$IO/out" 2>/dev/null; then
            sed -n "s/^$id //p" "$IO/out" | sed '$d'
            return 0
        fi
        if [ $((i % 20)) = 19 ]; then
            if game_pid > /dev/null; then seen=1; elif [ -n "$seen" ] || [ "$i" -gt 900 ]; then
                sed -n "s/^$id //p" "$IO/out" 2>/dev/null; echo "the game is gone"; return 1
            fi
        fi
        sleep 0.1
    done
    echo "no answer after $limit s"
    return 1
}

# Stops the run if the game makes sound after all: the tests run while the computer is in use.
guard_sound() {
    local i p
    command -v pactl > /dev/null || return 0
    for i in $(seq 1 90); do
        sleep 2
        [ -f "$RIG/run.pid" ] || return 0
        for p in $(pactl -f json list sink-inputs 2>/dev/null | python3 -I -c '
import json, sys
for s in json.load(sys.stdin):
    p = s.get("properties", {})
    if "eldenring" in (p.get("application.name", "") + p.get("application.process.binary", "")).lower(): print(p.get("application.process.id", 0))' 2>/dev/null); do
            if grep -qz "^WINEPREFIX=$RIG/pfx" "/proc/$p/environ" 2>/dev/null; then
                echo "the game has a sound stream, run stopped" > "$RIG/sound-guard.txt"
                stop
                return 1
            fi
        done
    done
}

stop() {
    local pid out label started
    # Only this prefix's processes.
    WINEPREFIX=$RIG/pfx "$PROTON/files/bin/wineserver" -k 2>/dev/null || true
    pid=$(cat "$RIG/run.pid" 2>/dev/null || true)
    if [ -n "$pid" ]; then
        sleep 2
        kill -- "-$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
    fi
    rm -f "$RIG/run.pid"
    drop_cache
    # What this run has read counts as memory of this session, though nobody needs it any more.
    python3 -I - "$RIG" "$ROOT/work" "$GAME/elden" <<'PY'
import os, sys
for top in sys.argv[1:]:
    for folder, _, files in os.walk(top):
        for name in files:
            path = os.path.join(folder, name)
            try:
                if os.path.islink(path) or os.path.getsize(path) < 1 << 18: continue
                f = os.open(path, os.O_RDONLY); os.posix_fadvise(f, 0, 0, os.POSIX_FADV_DONTNEED); os.close(f)
            except OSError: pass
PY
    [ -f "$RIG/run.info" ] || return 0
    label=$(sed -n 's/^label=//p' "$RIG/run.info"); started=$(sed -n 's/^started=//p' "$RIG/run.info")
    out=$RIG/runs/$started-$label
    mkdir -p "$out"
    mv "$OUT"/*.png "$OUT"/perf-*.data "$IO"/*.csv "$out/" 2>/dev/null || true
    cp "$OUT/gamescope.log" "$IO/out" "$RIG/game/probe/probe.log" "$RIG"/game/elden/*.log "$RIG"/game/elden/*.toml "$out/" 2>/dev/null || true
    [ -f "$RIG/sound-guard.txt" ] && cat "$RIG/sound-guard.txt"
    rm -f "$RIG/run.info"
    ln -sfn "$out" "$RIG/last"
    echo "$out"
}

# The game's archives stay in the file cache and count as this session's memory, which other sessions wait for.
drop_cache() {
    local f
    for f in "$RIG"/game/*.bdt "$RIG"/game/sd/*.bdt "$RIG"/game/eldenring.exe; do dd if="$f" iflag=nocache count=0 2>/dev/null || true; done
}

keep_cache_small() {
    while [ -f "$RIG/run.pid" ]; do sleep 10; drop_cache; done
}

# A fault in here can take down the whole desktop, so the game only runs while nobody uses it. The script says whether that is so.
away() { :; }

leave_when_wanted() {
    while [ -f "$RIG/run.pid" ]; do sleep 2; away || { date +%T >> "$RIG/left"; stop; }; done
}

display() { cut -d' ' -f"$1" "$OUT/display" 2>/dev/null; }

# (A function, so that bash has read the whole file before it starts: it can be edited while a run is active.)
main() {
    case ${1:-} in
        setup) shift; setup "$@"; prepare_prefix ;;
        start) shift; start "$@" ;;
        x) tell "$2" "${3:-600}" ;;
        stop) stop ;;
        shot)
            rm -f "$2"
            GAMESCOPE_WAYLAND_DISPLAY=$(display 2) gamescopectl screenshot "$(realpath -m "$2")" > /dev/null
            # Written in the background. A whole PNG ends with this.
            for _ in $(seq 40); do
                sleep 0.1
                [ -s "$2" ] && tail -c 8 "$2" | grep -qa IEND && break
            done ;;
        key) shift; DISPLAY=$(display 1) xdotool "$@" ;;
        pid) game_pid ;;
        perf)
            local p; p=$(game_pid); [ -n "$p" ] || die "the game is not running"
            mkdir -p "$RIG/perf"; cat "/proc/$p/maps" > "$RIG/perf/perf-$3.maps"
            python3 -I "$ROOT/tools/threads.py" "$p" "$2" > "$RIG/perf/perf-$3.threads" &
            perf record -q -e "${EVENT:-cycles:u}" ${COUNT:+-c $COUNT} --clockid monotonic_raw --user-callchains $([ -n "${COUNT:-}" ] || echo -F "${HZ:-499}") --call-graph "dwarf,${STACK:-16384}" $([ -n "${MAIN:-}" ] && echo -t || echo -p) "$p" \
                -o "$RIG/perf/perf-$3.data" -- sleep "$2" 2> "$RIG/perf/perf-$3.txt" > /dev/null
            wait
            head -"${LINES_SHOWN:-14}" "$RIG/perf/perf-$3.threads" ;;
        log) tail -n "${2:-20}" "$RIG/game/probe/probe.log" ;;
        status) cat "$RIG/run.info" 2>/dev/null || echo "no run"; game_pid || true; tail -n 3 "$RIG/game/probe/probe.log" 2>/dev/null || true ;;
        *) sed -n '2,22p' "$0" ;;
    esac
}
main "$@"; exit
