//Kernel functions of the UEFI port that have no original. The patched files
//listed in docs/RustPort-Plan.md 5.6 call them instead of VGA ports.

#help_index "Graphics/Scrn"
public extern U0 FBUpdate(U8 *planes,Bool flush=FALSE);
//Show the 4 color planes of the 640x480 scrn, as $LK,"DCBlotColor4",A="MN:DCBlotColor4"$() makes them.

#help_index "Graphics/Color"
public extern U0 FBPaletteSet(I64 color_num,I64 bgr48); //A CBGR48.
public extern I64 FBPaletteGet(I64 color_num); //A CBGR48 with 6 bits a color.

#help_index "Boot"
public extern Bool PowerOff();
//Turn the machine off through ACPI S5. Returns FALSE, with the reason in the serial log, if it cannot.
public extern Bool NVMeInstall();
//Install this system onto a blank QEMU NVMe disk: a FAT32 EFI partition with the boot files and an empty RedSea partition, drive C after a reboot. Returns FALSE, with the reason in the serial log, if it cannot.
#help_index ""
