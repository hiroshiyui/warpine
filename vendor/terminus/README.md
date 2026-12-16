# Terminus Font, 8 × 14

`ter-u14n.bdf`: the 14-pel normal face of Terminus Font 4.49.1 by Dimitar
Toshkov Zhekov, from the release tarball
<https://downloads.sourceforge.net/project/terminus-font/terminus-font-4.49/terminus-font-4.49.1.tar.gz>
(SHA-256 `d961c1b781627bf417f9b340693d64fc219e0113ad3a3af1a3424c7aa373ef79`,
the same as Debian's source package of 4.49.1); the file's own SHA-256 is
`fb6aaad8bebe5ee824e914635b3f4e17a82f1673dea37f083e9adde285d7de32`.

Licence: the SIL Open Font License 1.1 (`OFL.TXT`), with Reserved Font Name
"Terminus Font". Warpine does not rename or ship the font as a font: `build.rs`
reads its glyphs into a table for `VioGetFont`'s ROM font of 8 × 14 cells
(ADR-0012 addendum 2026-12-16), and `warpine --licenses` carries the notice.
