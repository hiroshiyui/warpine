.* SPDX-License-Identifier: GPL-3.0-or-later
.* pm_helpart_test's help library, bound as a resource and written to
.* C:\ARTTEST.HLP: a fitted picture, a hypergraphic one whose links
.* (:artlink.) lead to the panel "Two", and a run-in one (wipfc -q arttest.ipf, with
.* samples/pm_bitmap_test/quadrants.bmp beside it).
:userdoc.
:title.Art test
:h1 res=1.Pictures
:p.A fitted picture.
:artwork name='quadrants.bmp' align=right fit.
:p.A picture with links.
:artwork name='quadrants.bmp'.
:artlink.
:link reftype=hd res=2 x=0 y=0 cx=4 cy=4.
:link reftype=hd res=2.
:eartlink.
:p.A picture run in:
:artwork name='quadrants.bmp' runin.
This text runs beside the picture and goes on past it, wrapping to the window's width as any paragraph does.
:h1 res=2.Two
:p.The second panel.
:euserdoc.
