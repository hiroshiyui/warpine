#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# fuzz/seed.sh - starting inputs for the fuzz targets, from the repository's
# own built samples (Open Watcom's, and samples/build/*): LX programs and
# DLLs for lx_parse and lx_fixup, message files for msgfile,
# resource scripts for os2rc, IDL files for somidl, and lx-link's inputs (ELF objects, resource
# files, DLLs, message files) for lx_link, each behind the byte that picks
# its kind (fuzz_targets/lx_link.rs), bitmap files for bitmap, and the
# resource files behind each of res_templates' five kinds, pointer and
# icon files for pointer, WAV files for wav, and a CONFIG.SYS and a
# profile written here for config_sys and profile, the resolver's
# inputs, setup strings for wps_setup, an EA list for fea2_list, and
# console output with escape sequences for ansi,
# the samples' REXX scripts for rexx_compile, and
# the samples' first pages and small programs whole for lx_exepack.
# ddf_text, desktop_proto, desktop_model, input_engine, gpi_region, loader_runtime, page_map, we_args and we_structs start from nothing;
# libFuzzer finds its tags quickly.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
mkdir -p corpus/lx_parse corpus/ddf_text corpus/lx_fixup corpus/msgfile corpus/desktop_proto corpus/os2rc corpus/somidl corpus/somir_file corpus/help_table corpus/lx_link corpus/bitmap corpus/print_forms corpus/wallpaper_value corpus/res_templates corpus/translate corpus/pointer corpus/wav corpus/config_sys corpus/profile corpus/resolver corpus/wps_setup corpus/fea2_list corpus/ipf_file corpus/ipf_bitmap corpus/lx_exepack corpus/suballoc_table corpus/ansi corpus/rexx_compile corpus/wap_pgp corpus/wap_zip corpus/wap_manifest corpus/wap_imports corpus/cpp corpus/bus_proto corpus/gpu_proto corpus/hostbus_message corpus/input_engine corpus/svc_file corpus/host_settings corpus/host_font corpus/fontconfig_conf corpus/font_face corpus/net_tables corpus/package_starter corpus/desktop_model corpus/desktop_state corpus/gpi_region corpus/pm_records corpus/session_records corpus/keeper_proto corpus/pm_structs corpus/lx_resources corpus/loader_image corpus/loader_runtime corpus/page_map corpus/we_args corpus/we_structs
n=0
while IFS= read -r -d '' f; do
    case $(head -c 2 "$f" | od -An -c | tr -d ' ') in
        MZ) cp -- "$f" "corpus/lx_parse/$(sha256sum -- "$f" | cut -c1-16)"
            cp -- "$f" "corpus/lx_fixup/$(sha256sum -- "$f" | cut -c1-16)"
            cp -- "$f" "corpus/lx_resources/$(sha256sum -- "$f" | cut -c1-16)"
            cp -- "$f" "corpus/loader_image/$(sha256sum -- "$f" | cut -c1-16)"
            n=$((n + 1)) ;;
    esac
done < <(find ../samples -type f \( -name '*.exe' -o -name '*.dll' \) -size -2048k -print0)
# A WE program (ADR-0179) for lx_parse and lx_fixup: its extension and
# 64-bit fixups, when GCC and this build's lx-link are there.
LX_LINK=${LX_LINK:-../target/debug/lx_link}
if command -v gcc >/dev/null && [ -x "$LX_LINK" ]; then
    we=$(mktemp -d)
    printf 'unsigned DosWrite(unsigned, const void *, unsigned, unsigned *);\nstatic const char *msg = "seed";\nstatic const char **p = &msg;\nvoid _start(void) { unsigned w; DosWrite(1, *p, 4, &w); }\n' > "$we/we.c"
    if gcc -m64 -O1 -ffreestanding -fno-pic -mcmodel=small -fno-stack-protector -c "$we/we.c" -o "$we/we.o" 2>/dev/null \
        && "$LX_LINK" --we "$we/we.o" -o "$we/we.exe" >/dev/null 2>&1; then
        cp -- "$we/we.exe" corpus/lx_parse/we-seed
        cp -- "$we/we.exe" corpus/lx_fixup/we-seed
        cp -- "$we/we.exe" corpus/loader_image/we-seed
    fi
    rm -rf -- "$we"
fi
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/msgfile/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../target -type f -name '*.msg' -size -1024k -print0 2>/dev/null)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/os2rc/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk -type f -name '*.rc' -size -1024k -print0)
# somidl: IDL files, Open Watcom's SOM samples among them (local only:
# the corpus is not committed).
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/somidl/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk ../vendor/watcom/samples -type f -name '*.idl' -size -1024k -print0 2>/dev/null)
# wap_zip and wap_manifest: the packages `make -C samples/wap_hello
# package` wrote, and every manifest (a program's permissions file,
# ADR-0211 decision 6, is the same subset and read by the same target).
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/wap_zip/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -type f -iname '*.wap' -size -2048k -print0 2>/dev/null)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/wap_manifest/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../apps -type f -name 'WAP.TOML' -print0)
# wap_pgp: GnuPG's certificates of tests/pgp, each led by its length and
# followed by the signature of its name, or `good`'s.
for f in ../tests/pgp/*.key; do
    name=$(basename "$f" .key)
    sig=../tests/pgp/$name.sig
    [ -e "$sig" ] || sig=../tests/pgp/good.sig
    len=$(stat -c %s "$f")
    { printf "\\x$(printf %02x $((len >> 8)))\\x$(printf %02x $((len & 255)))"; cat "$f" "$sig"; } > "corpus/wap_pgp/$name"
done
# net_tables: the host's own tables, each after its kind and a room of
# 4096 bytes.
for kind in 0:dev 1:arp 2:route; do
    { printf "\\x0${kind%%:*}\\x00\\x10"; head -c 65536 "/proc/net/${kind#*:}" 2>/dev/null || true; } \
        > "corpus/net_tables/${kind#*:}"
done
# svc_file: the samples' service files.
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/svc_file/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -type f -iname '*.SVC' -print0)
# permission_store: a store of every line (ADR-0211 decision 3).
mkdir -p corpus/permission_store
printf 'warpine-grants 1\nsigner 0123abcd\nallowed network server\nkeep rw C:\\DOCS\\A.TXT\nonce ro D:\\B.TXT\n' \
    > corpus/permission_store/full
# metafile: stored metafiles (ADR-0212 decision 4): a header with its
# description and a stored-block picture of 2 x 1 pels, and the same cut.
mkdir -p corpus/metafile
printf 'WRPMETA\032\001\000\003\000\002\000\000\000\001\000\000\000\000\000\000\000\013\000\000\000Box\001\006\000\371\377\377\000\000\000\000\377' \
    > corpus/metafile/two-pels
head -c 30 corpus/metafile/two-pels > corpus/metafile/cut
# clip_picture: a bitmap on the clipboard (ADR-0249) of 2 x 1 pels, and the same cut.
mkdir -p corpus/clip_picture
printf '\002\000\000\000\001\000\000\000\030\000\000\000\001\000\000\000\377\000\000\000\000\377\000\000' > corpus/clip_picture/two-pels
head -c 20 corpus/clip_picture/two-pels > corpus/clip_picture/cut
# po: Warpine's own translations (ADR-0237).
mkdir -p corpus/po
for f in ../texts/*/*.po; do cp -- "$f" "corpus/po/$(sha256sum -- "$f" | cut -c1-16)"; done
# uls_text: names of locales and of attributes, and a text for transforms (ADR-0234).
mkdir -p corpus/uls_text
printf '\000\377jaJPja_JP.UTF-8' > corpus/uls_text/locale
printf '\000\377xxxxja_JP ja_JP de_DE ja_JP ja_JP zh_TW' > corpus/uls_text/six
printf '\000\377xxxxalpha xdigit' > corpus/uls_text/attributes
printf '\005\003xxxx\113\060\231\060\176\377\236\377' > corpus/uls_text/kana
for l in a A b B C d e G H I j m M p r S U V W x X y Y Z; do printf '%%\000%s\000 \000' "$l"; done > corpus/uls_text/formats.tmp
{ printf '\001\377xxxx'; cat corpus/uls_text/formats.tmp; } > corpus/uls_text/date
rm corpus/uls_text/formats.tmp
printf '\002\377xxxx%%\000n\000%%\000=\000*\000#\0005\000n\000%%\000-\0009\000.\0001\000i\000%%\000(\000!\000n\000' > corpus/uls_text/money
printf '\020\377xxxx-\0001\000,\0002\0005\000e\0002\000' > corpus/uls_text/number
# host_settings: a settings file of every table (ADR-0204).
printf '[settings]\nformat = "1"\n[drive-D]\npath = "/srv/os2"\nlabel = "DATA"\nread-only = true\n[desktop]\nsize = "1280x800"\nscale = 1.5\nshared = false\n[fonts]\ndirectories = ["/a", "/b"]\n[locale]\ncountry = 81\n[log]\nlevel = "warn,warpine::loader=debug"\n[sound]\nenabled = false\n[high-memory]\narea = "128G"\nframes = "8G"\n[package-1]\nid = "org.example.app"\ndeny = ["network", "documents:rw"]\nallow = ["D:\\\\DATA:rw", "sound"]\n' \
    > corpus/host_settings/full
# fontconfig_conf: a configuration with comments, prefixes and includes.
printf '<?xml version="1.0"?>\n<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">\n<fontconfig>\n<!-- c -->\n<dir>/usr/share/fonts</dir>\n<dir prefix="xdg">fonts</dir>\n<dir>~/.fonts</dir>\n<include ignore_missing="yes">conf.d</include>\n<include prefix="xdg">fontconfig/fonts.conf</include>\n<dir>/a&amp;b&#x41;</dir>\n</fontconfig>\n' > corpus/fontconfig_conf/fonts.conf
printf '<fontconfig><dir>/one</dir><dir>/two' > corpus/fontconfig_conf/broken

# host_font: IBM Plex Mono and a CJK face's file (ADR-0205).
cp ../vendor/ibm-plex/IBMPlexMono-Regular.ttf corpus/host_font/plex-mono
cp ../vendor/ibm-plex/IBMPlexSansJP-Regular.ttf corpus/host_font/plex-jp
# print_forms: a DRIVDATA of the PDF printer's (A4 on its side).
{ printf '\060\0\0\0\001\0\0\0Warpine PDF Printer'; head -c 13 /dev/zero; printf 'WPDF\002\0\001\0'; } > corpus/print_forms/a4
# wallpaper_value: a value (mode, scale, path) then a picture: the small
# .BMP files and a PNG icon of the assets.
while IFS= read -r -d '' f; do
    { printf '\x01\x00\x00\x00\x02\x00\x00\x00C:\\P.PNG\x00'; cat -- "$f"; } \
        > "corpus/wallpaper_value/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../assets/src -type f \( -iname '*.bmp' -o -iname '*.png' \) -size -64k -print0 2>/dev/null)
# font_face: IBM Plex Mono, small enough to mutate well.
cp ../vendor/ibm-plex/IBMPlexMono-Regular.ttf corpus/font_face/plex-mono
# package_starter: one whole request (packets split at 0xFF, each led by
# its descriptor flag).
printf '\000A/home/u/APP.WAP\377\000Aexit 7\377\000EWARPINE_PID=12\377\001F\001\000\000\000\377\001P\377\000G\005\000\000\000' \
    > corpus/package_starter/request
printf '\000WARPINE_PID=12\000WARPINE_OS2ARGS=-x a\000' > corpus/package_starter/block
# wap_imports: the samples' programs and DLLs; cpp: the SDK's headers and
# the resource scripts.
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/wap_imports/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -type f \( -name '*.exe' -o -name '*.dll' \) -size -2048k -print0)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/cpp/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../sdk/include ../samples -type f \( -name '*.h' -o -name '*.rc' \) -size -1024k -print0)
# help_table: a table and a subtable as wrc writes them.
printf '\x01\x00\xc8\x00\xff\xff\x2c\x01\x00\x00' > corpus/help_table/table
printf '\x02\x00\x0a\x00\xe8\x03\x00\x00' > corpus/help_table/subtable
# somir_file: the Interface Repository files somidl -u wrote.
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/somir_file/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk -type f -name '*.ir' -size -1024k -print0 2>/dev/null)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/bitmap/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk -type f -iname '*.bmp' -size -1024k -print0)
# lx_link: the first byte picks the input's name: 0 .o, 1 .res, 2 .dll,
# 3 .msg.
m=0
while IFS= read -r -d '' f; do
    case $f in
        *.o) kind='\x00' ;;
        *.res) kind='\x01' ;;
        *.dll) kind='\x02' ;;
        *.msg) kind='\x03' ;;
        *) continue ;;
    esac
    { printf "$kind"; cat -- "$f"; } > "corpus/lx_link/$(sha256sum -- "$f" | cut -c1-16)"
    m=$((m + 1))
done < <(find ../samples ../sdk -type f \( -name '*.o' -o -name '*.res' -o -name '*.dll' -o -name '*.msg' \) -size -1024k -print0 2>/dev/null)
# res_templates: each resource file behind each parser's byte (0 dialog,
# 1 menu, 2 accelerators, 3 string bundle, 4 PRESPARAMS).
while IFS= read -r -d '' f; do
    for kind in 0 1 2 3 4; do
        { printf "\\x0$kind"; cat -- "$f"; } > "corpus/res_templates/$kind-$(sha256sum -- "$f" | cut -c1-16)"
    done
    # translate: the file as a program's resource and its translations.
    for kind in 0 1 2 3; do
        { printf "\\x0$kind"; cat -- "$f" "$f"; } > "corpus/translate/$kind-$(sha256sum -- "$f" | cut -c1-16)"
    done
done < <(find ../samples ../sdk -type f -name '*.res' -size -256k -print0 2>/dev/null)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/pointer/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk -type f \( -iname '*.ptr' -o -iname '*.ico' \) -size -1024k -print0)
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/wav/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -type f -iname '*.wav' -size -1024k -print0)
# No sample ships a WAV file: a minimal one (8 kHz, 8-bit mono, 8 frames).
printf 'RIFF\x2c\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x40\x1f\x00\x00\x40\x1f\x00\x00\x01\x00\x08\x00data\x08\x00\x00\x00\x80\x80\x80\x80\x80\x80\x80\x80' > corpus/wav/minimal
# CONFIG.SYS and profile seeds written here: the statements Warpine reads,
# and a profile with escapes.
printf 'REM seed\r\nTHREADS=512\r\nLIBPATH=.;C:\\OS2\\DLL;C:\\LIB\r\nSET PATH=C:\\BIN;C:\\\r\nSET TMP=\r\n' > corpus/config_sys/seed
printf '; warpine-profile 1\n["App"]\n"Key" = "value\\0"\n"Blob" = "\\x01\\xff\\"\\\\"\n' > corpus/profile/seed
# pm_records seeds: a window position record, a profile path, a font
# value and start options.
{ printf 'WRPWPOS1'; head -c 44 /dev/zero; } > corpus/pm_records/winpos
printf 'C:\\OS2\\OS2.INI\n' > corpus/pm_records/profile_path
printf '10.Helv.Underscore\0' > corpus/pm_records/font
# A session-restore record (ADR-0199).
printf 'PROGRAM=C:\\APPS\\EDIT.EXE\nPARAMETERS=notes.txt\nSTARTUPDIR=C:\\WORK\nPOS=40,50,400,300,2\n\0' > corpus/pm_records/session
printf '3;0,10,20,300,200;Title' > corpus/pm_records/start
# desktop_state seed: the record of state.rs's test, every table filled.
base64 -d <<< 'AVdEUwIAAACIEwAAAAAAACgjAAAAAAAAoA8AAAAAAADcBQAA6AMAAAAFAACEAwAAUQAAAAEAAAAAAQAAAAIAAAADAAAABAAAAAUAAAAGAAAABwAAAAgAAAAJAAAACgAAAAsAAAAMAAAADQAAAA4AAAAPAAAAEAAAABEAAAASAAAAEwAAABQAAAAVAAAAFgAAABcAAAAYAAAAGQAAABoAAAAbAAAAHAAAAB0AAAAeAAAAHwAAACAAAAAhAAAAIgAAACMAAAAkAAAAJQAAACYAAAAnAAAAKAAAAAcAAAACAAAAAwAAAAAAAABkAAAATQAAAAAAAAAAAQQAAAAAAAAAAQAAAAAAAAADAAAAZQAAAE4AAAAAAAAAAQEEAAAAAAAAAAkAAAAAAAAABQAAAGYAAABPAAAAAAAAAAEAAwAAAAAQQAAAEBAABRAQAAUQEAAJAAEAAQAAAAAAAAABAQABAAAQEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABgAAAOaXpeacrAIAAAAAwAAAAgAAAAMAAABPbmUFwAAAAQAAAAMAAABUd28JAAAAAQAAAAQAAAABAAAACgAAAERSTV9PQkpFQ1QCAAAAAQQAAAAAAAAACQAAAAAAAAAABcAAAAEAAAAABQAAAAEEAAAAAQAAAA==' > corpus/desktop_state/seed
# session_records seeds: a queue request, a thread record and a service
# manager's record.
printf '\001\001\000\000\000\004\000\000\000\000\000\000\000\001\000\000\000\011\000\\QUEUES\\A' > corpus/session_records/queue
printf '42 1234 3 7\n' > corpus/session_records/thread
printf 'manager 930 4\nrun 3 4 WEB\nagain DB\nlast 5 6 X\r' > corpus/session_records/service
# keeper_proto seeds: a request to end a process, and a list of one.
printf 'E\001\052\000\000\000\007\000\000\000\000\000\000\000' > corpus/keeper_proto/end
{ printf 'R\001\001\052\000\000\000'; head -c 41 /dev/zero; printf '\005A.EXE\005org.a'; head -c 8 /dev/zero; } > corpus/keeper_proto/list
# pm_structs seed: an SWCNTRL with a title (96 bytes).
{ head -c 28 /dev/zero; printf 'Title'; head -c 63 /dev/zero; } > corpus/pm_structs/swcntrl
# resolver: a DNS answer with a compression pointer (kind 0), hosts,
# networks and resolv.conf lines (1-3), a name (4), services lines (5),
# protocols lines (6), a RESOLV2 file (7), socket addresses (8) and BIND
# 4.9's network numbers and NSAP addresses (9).
printf '\x00\x12\x34\x81\x80\x00\x01\x00\x01\x00\x00\x00\x00\x03www\x07example\x03com\x00\x00\x01\x00\x01\xc0\x0c\x00\x01\x00\x01\x00\x00\x0e\x10\x00\x04\x5d\xb8\xd8\x22' > corpus/resolver/answer
printf '\x01127.0.0.1 localhost lh # c\n::1 ip6-localhost\n10.0.0.2\tbox\n' > corpus/resolver/hosts
printf '\x06ip 0 IP\r\nicmp 1 ICMP\r\nxns-idp 22\n' > corpus/resolver/protocols
printf '\x07domain a.example\r\nnameserver 192.0.2.53\n' > corpus/resolver/resolv2
printf '\x05ftp 21/tcp\r\nwww 80/tcp http web # c\r\nbad 99999/udp\n' > corpus/resolver/services
printf '\x02loopback 127\nlink-local 169.254.0.0\n' > corpus/resolver/networks
printf '\x03nameserver 192.0.2.53\nsearch example.com lan\ndomain example.org\n' > corpus/resolver/resolv_conf
printf '\x08\x10\x10\x02\x00\x50\x7f\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00' > corpus/resolver/sockaddr_in44
printf '\x08\x1c\x18\x00\x00\x35\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00' > corpus/resolver/sockaddr_in6
printf '\x04www.example.com.' > corpus/resolver/name
printf '\x0910.1.2/23' > corpus/resolver/inet_net
printf '\x090x47.0005.80ff' > corpus/resolver/nsap
printf '\x08OBJECTIDTITLE=Lunch^;today;TEXT=soup;OBJECTID=<WP_C>;NODELETE=YES' > corpus/wps_setup/create
printf '\x1c\x00\x00\x00\x00\x00\x00\x00\x00\x04\x03\x00MINE\x00abc\x00\x00\x00\x00\x00\x00\x00' > corpus/fea2_list/one
# An INF book compiled by Open Watcom's wipfc from Warpine's own source.
ROOT=$(cd .. && pwd)
W="$ROOT/vendor/watcom"
if [ -x "$W/binl64/wipfc" ]; then
    (cd corpus/ipf_file && WATCOM="$W" WIPFC="$W/wipfc" "$W/binl64/wipfc" -q -inf "$ROOT/tests/ipf/book.ipf" -o book.inf) || true
fi
# A help library with a bitmap (:artwork.), for both help-file targets.
cp -- "$ROOT/tests/ipf/artwork.hlp" corpus/ipf_file/artwork.hlp
cp -- "$ROOT/tests/ipf/artwork.hlp" corpus/ipf_bitmap/artwork.hlp
# lx_exepack: a page-size picker byte (0: an LX page), then the start
# of each sample program, as data to expand and as a page to pack.
while IFS= read -r -d '' f; do
    { printf '\0'; head -c 4096 -- "$f"; } > "corpus/lx_exepack/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -maxdepth 2 -type f -name '*.exe' -size -2048k -print0)
# ... and the picker byte 2, then a whole small program, for repack.
while IFS= read -r -d '' f; do
    { printf '\2'; cat -- "$f"; } > "corpus/lx_exepack/repack-$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples -maxdepth 2 -type f -name '*.exe' -size -64k -print0)
cp -- "$ROOT/tests/ipf/artlink.hlp" corpus/ipf_file/artlink.hlp
# One with a place for the program's text and a control area.
cp -- "$ROOT/samples/pm_ddf_test/pm_ddf_test.hlp" corpus/ipf_file/ddf.hlp
# A shared suballocation table: two pools, two processes, free ranges.
printf 'warpine-suballoc 1\n234881024 4096 0 1:1,2:3 234881152:3968\n234889216 72 1 5:1 -\n' > corpus/suballoc_table/seed
printf '\033[2J\033[1;31mred\033[0m\033[0;68;"dir";13p\033["k";"OK"p\033[=7l\033[6n' > corpus/ansi/seed
# rexx_compile: the samples' and the SDK's REXX scripts (.CMD), and a
# few structures.
while IFS= read -r -d '' f; do
    cp -- "$f" "corpus/rexx_compile/$(sha256sum -- "$f" | cut -c1-16)"
done < <(find ../samples ../sdk ../apps -type f \( -iname '*.cmd' -o -iname '*.rex' \) -size -1024k -print0 2>/dev/null)
printf '/* */\ndo i = 1 to 3\n  if i // 2 then say i; else nop\nend\nselect\n when x then nop\n otherwise nop\nend\n' > corpus/rexx_compile/seed
# Batches of Vulkan calls: a vkDestroyFence, a vkQueueSubmit of one empty
# VkSubmitInfo.
printf '\x17\0\0\0\x10\0\0\0\x01\0\0\0\0\0\0\0\x02\0\0\0\0\0\0\0' > corpus/gpu_proto/destroy
{ printf '\x13\0\0\0\x66\0\0\0\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\x01\x04\0\0\0'; head -c 68 /dev/zero; printf '\0\0\0\0\xff\x02\0\0\0\0\0\0\0'; } > corpus/gpu_proto/submit
# OpenGL's: an array drawn by its elements, a light's four values, a curve's
# two points, a texture whose pels went before it.
printf '\5\4\1\0\x2c\0\0\0\4\0\0\0\1\0\0\0\1\0\0\0\4\0\0\0\0\0\0\0\0\0\0\0\2\0\0\0\6\x14\0\0\x08\0\0\0\0\0\0\0\0\0\0\0' > corpus/gpu_proto/gl-draw
printf '\x4c\1\1\0\x1c\0\0\0\0\x40\0\0\0\x12\0\0\x10\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0' > corpus/gpu_proto/gl-light
printf '\x0f\1\1\0\x30\0\0\0\x97\x0d\0\0\0\0\0\0\0\0\0\0\3\0\0\0\2\0\0\0\x18\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0' > corpus/gpu_proto/gl-map
printf '\6\4\1\0\x0c\0\0\0\1\2\3\4\1\2\3\4\1\2\3\4\x0a\0\1\0\x28\0\0\0\xe1\x0d\0\0\0\0\0\0\3\0\0\0\2\0\0\0\2\0\0\0\0\0\0\0\7\x19\0\0\1\x14\0\0\xfe\xff\xff\xff\x0c\0\0\0' > corpus/gpu_proto/gl-picture
printf '\x07\x14\x01\0\x68\0\0\0\x04\0\0\0\0\0\0\0\x03\0\0\0\x01\0\0\0\x02\0\0\0\0\0\0\0\0\0\0\0\x01\x14\0\0\x01\0\0\0\x03\0\0\0\0\x01\x02\0\x01\0\0\0\0\0\0\0\x02\0\0\0\x06\x14\0\0\0\0\0\0\0\0\0\0\x08\0\0\0\0\0\0\0\x18\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0' > corpus/gpu_proto/es-draw
printf '\xb4\x10\x01\0\x14\0\0\0\x01\0\0\0\x02\0\0\0\x8c\x8c\0\0\x04\0\0\0\x61\0\x62\0' > corpus/gpu_proto/es-names
printf '\x6f\x10\x01\0\x38\0\0\0\xe1\x0d\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x02\0\0\0\x02\0\0\0\x07\x19\0\0\x01\x14\0\0\x01\0\0\0\x0e\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0' > corpus/gpu_proto/es-picture
printf '\x40\x10\x01\0\x08\0\0\0\x1d\x82\0\0\x01\0\0\0\xd8\x10\x01\0\x14\0\0\0\x01\0\0\0\0\0\0\0\x01\0\0\0\x05\0\0\0\0\0\0\0' > corpus/gpu_proto/es-get
echo "fuzz/seed.sh: $n programs and DLLs, $m lx-link inputs as seeds"
