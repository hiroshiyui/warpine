.* SPDX-License-Identifier: CC-BY-SA-4.0
.* Warpine's own Workplace Shell help library (ADR-0143): our own text,
.* compiled by Open Watcom's wipfc into wphelp.hlp, which Warpine embeds.
.* The panel numbers are Warpine's own (sdk/wps/wpsint.h, WRP_WPS_HELP_*).
.* Rebuild: assets/src/help.sh
:userdoc.
:title.Workplace Shell Help
:h1 res=100 name=WPOBJECT.Objects
:i1 id=objects.objects
:i2 refid=objects.pop-up menu
:p.Everything on the desktop is an object: a file, a folder, a program,
or a shadow that stands for another object.
:p.Open an object by double-clicking its icon. Click it with mouse button 2
to see its pop-up menu: from there you can open it, copy it, move it,
create a shadow of it or delete it.
:p.An object remembers its title, its style and where its icon stands in
its folder.
:p.See also :link reftype=hd res=120.Folders:elink. and
:link reftype=hd res=110.Data files:elink..
:h1 res=110 name=WPDATAFILE.Data files
:i1.data files
:p.A data file is a file on one of your drives that holds your work:
a letter, a picture, a table.
:p.Its title is the file's name. Copying or moving the object copies or
moves the file, and deleting the object deletes the file.
:p.See also :link reftype=hd res=100.Objects:elink..
:h1 res=120 name=WPFOLDER.Folders
:i1 id=folders.folders
:i2 refid=folders.views
:p.A folder holds other objects. It is a directory on one of your drives.
:p.A folder opens in an icon view, a tree view or a details view. Click the
background of an open folder with mouse button 2 to choose another view,
refresh the view, arrange or sort its icons, or select every object in it.
:h1 res=130 name=WPDESKTOP.Desktop
:i1.desktop
:p.The desktop is the folder that fills the screen. It holds the objects
you use most.
:p.Click the desktop's background with mouse button 2 to see its menu.
:h1 res=140 name=WPPROGRAM.Programs
:i1.programs
:p.A program object starts a program. Double-click it to start the program;
the object keeps the program's name, its parameters and the directory it
starts in.
:h1 res=150 name=WPCOLORPALETTE.Color Palette
:i1.palettes
:p.The Color Palette gives a window of any program a background colour of
your choice. Drag a colour with mouse button 2 and drop it on the window;
hold Ctrl as you drop to colour its text instead. :hp2.Default:ehp2.
gives the window back its own colours.
:p.Without a mouse, choose a colour with the arrow keys, Home and End, then
press Enter or select :hp2.Apply to...:ehp2. and pick the window from the
list. Check :hp2.For the text:ehp2. to colour its text.
:p.Each colour shows its name and how well white or black text reads on it,
as a contrast ratio; 4.5:1 or more reads well, 3:1 only for large text.
To change a colour, type it as #RRGGBB and select :hp2.Change:ehp2..
:p.A colour you give a program's window is kept, and the window gets it
again when the program next starts. Text over it stays readable: Warpine
turns it black or white, or outlines it.
:h1 res=160 name=WPWALLPAPERPALETTE.Wallpaper Palette
:i1.wallpapers
:p.The Wallpaper Palette puts an image behind a window of any program.
Drag an image with mouse button 2 and drop it on the window, or choose it
with the arrow keys and press Enter to pick the window from a list.
:p.Choose how the image is laid out before you drop it:
:hp2.Centred:ehp2., :hp2.Tiled:ehp2., :hp2.Scaled:ehp2. or
:hp2.Fill:ehp2., which covers the window keeping the image's shape.
:p.The palette lists the PNG and .BMP images in C&colon.\WARPINE\WALLPAPERS
and C&colon.\OS2\BITMAP. Select :hp2.Add...:ehp2. to add another.
:p.An image you give a program's window is kept, and the window gets it
again when the program next starts.
:h1 res=200 name=WPSETTINGSGENERAL.General page
:i1 id=settings.settings notebook
:i2 refid=settings.General page
:p.The General page of an object's Settings notebook holds its title and
shows its icon. A new title is taken as you type it; an empty title is
not taken.
:p.:hp2.Template:ehp2. marks the object a template, from which new
objects like it are made.
:p.Undo puts back the title and template mark the page started with;
Default gives the object its class's title and clears the mark.
:h1 res=210 name=WPSETTINGSWINDOW.Window page
:i2 refid=settings.Window page
:p.The Window page sets how the object's windows behave.
:p.:hp2.Button appearance:ehp2. chooses a hide button or a minimize button
for the object's windows opened from now on.
:p.:hp2.Minimize button behavior:ehp2. chooses what minimizing does: hide
the window, or minimize it to the desktop (minimizing to the viewer also
minimizes it to the desktop).
:p.:hp2.Object open behavior:ehp2. chooses whether opening the object again
shows the window that is already open or creates a new one.
:h1 res=220 name=WPSETTINGSPROGRAM.Program page
:i2 refid=settings.Program page
:p.The Program page names the program the object starts: its path and
file name, the parameters it is given and the directory it works in.
Each change is taken as you type it.
:p.Default clears the parameters and the working directory.
:h1 res=230 name=WPSETTINGSSORT.Sort page
:i2 refid=settings.Sort page
:p.The Sort page chooses the field a folder's objects are sorted by. Its
views are sorted by it when they open and when you choose Sort from the
folder's menu.
:p.With :hp2.Always maintain sort order:ehp2. checked, objects added to an
open view also take their place in that order.
:h1 res=240 name=WPSETTINGSFILE.File pages
:i2 refid=settings.File pages
:p.The File pages of a file's or folder's Settings notebook describe the
file itself.
:p.The first page shows its physical name, the name it has on its drive,
and holds a :hp2.Subject:ehp2. of up to 40 characters. The second shows
when the file was last written, last accessed and created, and its size
with its extended attributes. The third holds :hp2.Comments:ehp2. and the
file's flags: archived, read only, hidden and system.
:p.The subject and comments are kept with the file, in its extended
attributes named .SUBJECT and .COMMENTS, and are taken as you type them.
Default clears them; the flags stay as they are.
:h1 res=250 name=WPSETTINGSDISK.Details page (drives)
:i2 refid=settings.Details page
:p.The Details page of a drive's Settings notebook shows the drive's
letter, the file system it holds, its label, and how large it is and how
much of it is free, in kilobytes.
:p.Nothing on this page can be changed; the drive's own settings are made
where the drive is set up.
:h1 res=260 name=WPSETTINGSPACKAGE.Package page
:i2 refid=settings.Package page
:p.The Package page of a Warpine Application Package (a .WAP file) shows
what its manifest says it is: its ID, its version and the program it runs.
:p.It also shows who signed the package, as the fingerprint of the signing
key, in four groups of four letters and digits. Compare it with the one
the package's maker publishes: the same fingerprint means the package is
as they signed it. A package that is not signed says so; one whose
signature does not hold is not run.
:p.Nothing on this page can be changed.
:h1 res=300 name=WPUSINGHELP.Using help
:i1 id=help.help
:i2 refid=help.Using help
:p.Help explains the object, window or page you are working with. Choose
:hp2.Help:ehp2. on an object's pop-up menu, or on a folder's menu bar, to
read about it; :hp2.General help:ehp2. shows the object's own panel, and
:hp2.Help index:ehp2. lists every topic of its help.
:p.Words shown in a different colour are links: select one to go to the
panel it names. The help window keeps the panel you are reading until you
choose another or close the window.
:h1 res=310 name=WPKEYSHELP.Keys help
:i2 refid=help.Keys help
:p.These keys work in the Workplace Shell's folders and on its objects:
:dl compact tsize=16.
:dt.Enter
:dd.Open the selected object.
:dt.Shift+F10
:dd.Show the selected object's pop-up menu.
:dt.Delete
:dd.Delete the selected objects.
:dt.F1
:dd.Show help for the object or window.
:dt.Ctrl+/
:dd.Select every object in the folder.
:dt.Ctrl+\
:dd.Deselect every object.
:dt.Arrow keys
:dd.Move the cursor between objects.
:edl.
:euserdoc.
