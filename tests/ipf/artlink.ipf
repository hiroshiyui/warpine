.* tests/ipf/artlink.hlp: compiled by wipfc with samples/pm_bitmap_test/quadrants.bmp beside it
.* (wipfc -q artlink.ipf): a fitted picture and a hypergraphic one with
.* links on two corners and on the whole picture; read by the ipf_file and
.* pm_helpview tests.
:userdoc.
:title.Art link test
:h1 res=1.Pictures
:p.Fitted.
:artwork name='quadrants.bmp' align=right fit.
:p.Map.
:artwork name='quadrants.bmp'.
:artlink.
:link reftype=hd res=2 x=0 y=0 cx=4 cy=4.
:link reftype=fn refid=fn1 x=4 y=4 cx=4 cy=4.
:link reftype=hd res=2.
:eartlink.
:p.After.
:fn id=fn1.Note:efn.
:h1 res=2.Two
:p.Second.
:euserdoc.
