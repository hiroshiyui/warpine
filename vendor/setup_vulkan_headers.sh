#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# vendor/setup_vulkan_headers.sh - Khronos' Vulkan headers and registry
# (ADR-0217):
#
#   ./vendor/setup_vulkan_headers.sh     # once, from anywhere in the repository
#
# It leaves in vendor/vulkan (not committed):
#   include/           the headers a WE program is built with ($(OS2_WE_VULKAN))
#   vk.xml             the registry, which `gen_vulkan` makes src/gpu/tables.rs
#                      and src/gpu/dispatch.rs from (both committed)
#   LICENSE.md
#
# Licence: Apache-2.0 (the registry Apache-2.0 OR MIT). The version is the one
# the ash crate was made from, so that its structures are these.
#
# Supply chain: files at a full commit SHA, over HTTPS only, refused unless
# their SHA-256 match. To move to another version, change the commit and the
# digests, with ash in Cargo.toml.
set -euo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
DIR="$ROOT/vendor/vulkan"
# v1.3.281
COMMIT=cfebfc96b2b0bce93da7d12f2c14cc01793ae25c
SITE="https://raw.githubusercontent.com/KhronosGroup/Vulkan-Headers/$COMMIT"

matches() { echo "$2  $1" | sha256sum -c --quiet - >/dev/null 2>&1; }

mkdir -p "$DIR/include/vulkan" "$DIR/include/vk_video"
while read -r sha path file; do
    to="$DIR/$file"
    matches "$to" "$sha" && continue
    rm -f -- "$to"
    curl --retry 5 --retry-all-errors --proto '=https' --tlsv1.2 -fsSL -o "$to.part" "$SITE/$path"
    if ! matches "$to.part" "$sha"; then
        echo "setup_vulkan_headers.sh: $path does not have the digest it should" >&2
        rm -f -- "$to.part"
        exit 1
    fi
    mv -- "$to.part" "$to"
done <<'END'
ac24e5ea920e4318e4d02c4086ae51f53cfb03feed06c18df1019e7ada1ec7bc LICENSE.md LICENSE.md
96e57e5d5713be1384eb6aa1fe41e1539512217507af182367810c8988cc719a registry/vk.xml vk.xml
c4cabbcf699c90cde344095ae54da9435d117951aad114ba3a540c5997d7906f include/vulkan/vk_platform.h include/vulkan/vk_platform.h
52297513cc6b6cc8db2921aa849f72e3f55d678b3a58a2c3eb297c02ded7a837 include/vulkan/vulkan.h include/vulkan/vulkan.h
ac75ebf921dd2a212c7394b953387d2af67f693167ed5de9b91833be4aa3d4e1 include/vulkan/vulkan_core.h include/vulkan/vulkan_core.h
f3ab53dbfdeb36a349f674656d50bd507f2e4b3c883343da74aace0df4f02a02 include/vk_video/vulkan_video_codec_av1std.h include/vk_video/vulkan_video_codec_av1std.h
96f923dc01cd3e266c081d88fa020525a20d63ffe4ce09a4c807a04ef3aaf97e include/vk_video/vulkan_video_codec_av1std_decode.h include/vk_video/vulkan_video_codec_av1std_decode.h
072ee6eac80e73d93bb4bfe0059f99e581fc8b55b1437236185bb4ff377914b1 include/vk_video/vulkan_video_codec_h264std.h include/vk_video/vulkan_video_codec_h264std.h
e1708b3996a740eeedb79f51d0f0e379f9bcae13566538375acaf73301023b58 include/vk_video/vulkan_video_codec_h264std_decode.h include/vk_video/vulkan_video_codec_h264std_decode.h
052a6e357be8d88bf4be0db1b3da5a9cc1a6011cf4b3533759ff588e1e26f9f1 include/vk_video/vulkan_video_codec_h264std_encode.h include/vk_video/vulkan_video_codec_h264std_encode.h
0cbdfd6c45ee8ca902e9c961cd7e49a4d601d443ea0ef2a60a8496b127ed397c include/vk_video/vulkan_video_codec_h265std.h include/vk_video/vulkan_video_codec_h265std.h
800946aa19d83d305d504e2e4141bc938f989e0cf8872cef97480238eefef1ea include/vk_video/vulkan_video_codec_h265std_decode.h include/vk_video/vulkan_video_codec_h265std_decode.h
7239f9f4e811546639111e562a8be1ec73ad5bef1c23d5fad80889f35e125e9c include/vk_video/vulkan_video_codec_h265std_encode.h include/vk_video/vulkan_video_codec_h265std_encode.h
78cf3c99d3d57afa7ab1782ec6018b4bcdbe273f2843d76e3375282db875b71e include/vk_video/vulkan_video_codecs_common.h include/vk_video/vulkan_video_codecs_common.h
END
echo "setup_vulkan_headers.sh: vendor/vulkan is ready"
