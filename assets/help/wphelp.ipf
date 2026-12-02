.* SPDX-License-Identifier: CC-BY-SA-4.0
.* Warpine's own Workplace Shell help library (ADR-0143): our own text,
.* compiled by Open Watcom's wipfc into wphelp.hlp, which Warpine embeds.
.* The panel numbers are Warpine's own (sdk/wps/wpsint.h, WRP_WPS_HELP_*).
.* Rebuild: assets/src/help.sh
:userdoc.
:title.Workplace Shell Help
:h1 res=100 name=WPOBJECT.Objects
:p.Everything on the desktop is an object: a file, a folder, a program,
or a shadow that stands for another object.
:p.Open an object by double-clicking its icon. Click it with mouse button 2
to see its pop-up menu: from there you can open it, copy it, move it,
create a shadow of it or delete it.
:p.An object remembers its title, its style and where its icon stands in
its folder.
:h1 res=110 name=WPDATAFILE.Data files
:p.A data file is a file on one of your drives that holds your work:
a letter, a picture, a table.
:p.Its title is the file's name. Copying or moving the object copies or
moves the file, and deleting the object deletes the file.
:h1 res=120 name=WPFOLDER.Folders
:p.A folder holds other objects. It is a directory on one of your drives.
:p.A folder opens in an icon view, a tree view or a details view. Click the
background of an open folder with mouse button 2 to choose another view,
refresh the view, arrange or sort its icons, or select every object in it.
:h1 res=130 name=WPDESKTOP.Desktop
:p.The desktop is the folder that fills the screen. It holds the objects
you use most.
:p.Click the desktop's background with mouse button 2 to see its menu.
:h1 res=140 name=WPPROGRAM.Programs
:p.A program object starts a program. Double-click it to start the program;
the object keeps the program's name, its parameters and the directory it
starts in.
:euserdoc.
