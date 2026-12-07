//Prints results of the file name and path functions of Kernel/BlkDev/DskStrA.HC and the
//drive letter functions of DskDrv.HC as "Name([arg],[arg])=result" lines, strings in
//brackets. The first lines give what the path functions depend on: the boot drive, the
//home directory and the current directory, which the probe sets.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/DskRef.HC
//The output is kept in klib/tests/ref/Dsk.txt; a test in klib/src/dsk/path.rs recomputes it.
U0 TName(U8 *n)
{
  U8 buf[64],ext[64],*st;
  st=FileExtDot(n);
  if (st)
    "FileExtDot([%s])=%d\n",n,st-n;
  else
    "FileExtDot([%s])=-1\n",n;
  StrCpy(buf,n);
  FileExtRem(buf,ext);
  "FileExtRem([%s])=[%s],[%s]\n",n,buf,ext;
  "IsDotZ([%s])=%d\n",n,IsDotZ(n);
  "IsDotC([%s])=%d\n",n,IsDotC(n);
  "FileAttr([%s],0)=%X\n",n,FileAttr(n,0);
  "FileAttr([%s],C10)=%X\n",n,FileAttr(n,0xC10);
  "FileNameChk([%s])=%d\n",n,FileNameChk(n);
  st=ExtChg(n,"X");
  "ExtChg([%s],[X])=[%s]\n",n,st;
  Free(st);
  st=ExtDft(n,"X.Z");
  "ExtDft([%s],[X.Z])=[%s]\n",n,st;
  Free(st);
  st=ToggleZorNotZ(n);
  "ToggleZorNotZ([%s])=[%s]\n",n,st;
  Free(st);
}

U8 *dr_mask[14]={"*","*.HC","*.HC*","*.HC;*.TXT","!*.HC","*;!*.Z","*/Dir/*","*.BIN;!B*",
	"A*;;*","","!*","*.HC*;!*/Dir/*","Dir/*","?.??"};
I64 dr_flags[7]={0,FUF_JUST_TXT,FUF_JUST_DD,FUF_JUST_SRC,FUF_JUST_AOT,FUF_JUST_JIT,
	FUF_JUST_GR};

U0 TMatch(U8 *n)
{
  I64 i,j;
  for (i=0;i<14;i++)
    "FilesFindMatch([%s],[%s],0)=%d\n",n,dr_mask[i],FilesFindMatch(n,dr_mask[i],0);
  for (j=1;j<7;j++)
    "FilesFindMatch([%s],[*],%X)=%d\n",n,dr_flags[j],FilesFindMatch(n,"*",dr_flags[j]);
}

U0 TDir(U8 *n)
{
  U8 *st=DirNameAbs(n);
  "DirNameAbs([%s])=[%s]\n",n,st;
  Free(st);
  st=FileNameAbs(n);
  "FileNameAbs([%s])=[%s]\n",n,st;
  Free(st);
}

U8 *dr_name[30]={"a","a.b",".","..","a.b.Z","a.Z",".Z","x..Z","a.b.C","a/b.c/d","a./b",
	"A.HC.Z","Dir.X/File","a..b","ends.","a.b.c.d","a*b","a b","a?","a:b","~","-x_y",
	"a/b","Name0123456789012345678901234567.TXT","Name01234567890123456789012345678.TXT",
	"Z","C",".C","a.b.z","A-B+C@D"};
U8 *dr_test[9]={"A.HC","A.HC.Z","C:/Dir/A.HC","C:/Dir.X/B.TXT","B.BIN","Dir/Sub/C.DD.Z",
	"x","C:/Dir/D.PRJ.Z","E.GR.Z"};
U8 *dr_dir[30]={"",".","..","../..","../../..","/","/A/B","A/B","C:","C:/X","::/X","~",
	"~/Y","~:/Z","A//B"," A/B ","./A/../B","D:/Q","c:/low","A/~/B","/..","C:A","A/",
	"/A/","::","A/./B/..","..A","A.B/C.D","~/..","x:/y/../.."};

U0 DskRef()
{
  I64 i;
  U8 *st;
  Cd("C:/Kernel/BlkDev");
  "boot=[%c]\n",blkdev.boot_drv_let;
  "home=[%s]\n",blkdev.home_dir;
  st=DirCur;
  "DirCur()=[%s]\n",st;
  Free(st);
  for (i=0;i<30;i++)
    TName(dr_name[i]);
  TName("");
  for (i=0;i<9;i++)
    TMatch(dr_test[i]);
  for (i=0;i<30;i++)
    TDir(dr_dir[i]);
  for (i='A';i<='Z';i++)
    "Let2BlkDevType(%c)=%d,%02X\n",i,Let2BlkDevType(i),DrvTextAttrGet(i);
  "Let2Let(0)=%c\n",Let2Let(0);
  "Let2Let(:)=%c\n",Let2Let(':');
  "Let2Let(~)=%c\n",Let2Let('~');
  "Let2Let(d)=%c\n",Let2Let('d');
  "DrvTextAttrGet(0)=%02X\n",DrvTextAttrGet(0);
  "DrvTextAttrGet(1)=%02X\n",DrvTextAttrGet('1');
}

DocMax(1000000); //the terminal keeps few lines otherwise
DskRef;
