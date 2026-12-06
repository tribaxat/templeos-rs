//Writes, copies and deletes files in a new directory D:/T (drive D is RedSea), then prints
//what FilesFind, FileFind, FileRead, IsDir, DirFile, FileNameAbs, Cd, Cd2DirEntry and the
//FOpen family give, as "Name([arg],flags)=result" lines. A directory entry is printed as
//name:attr:size, its name without the drive, the entries under it in braces.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/DskOpsRef.HC
//The output is kept in klib/tests/ref/DskOps.txt; the test reference_operations in
//klib/tests/dsk.rs does the same on a RAM disk and compares.
U8 do_buf[4096];

U0 PTree(CDirEntry *de)
{
  while (de) {
    "%s:%X:%d",de->full_name+2,de->attr,de->size;
    if (de->sub) {
      "{";
      PTree(de->sub);
      "}";
    }
    if (de->next)
      "|";
    de=de->next;
  }
}

U0 TFind(U8 *mask,I64 flags)
{
  CDirEntry *de;
  Silent;
  de=FilesFind(mask,flags);
  Silent(FALSE);
  "FilesFind([%s],%X)=",mask,flags;
  PTree(de);
  "\n";
  DirTreeDel(de);
}

U0 TFile(U8 *name,I64 flags)
{
  CDirEntry de;
  Bool res;
  Silent;
  res=FileFind(name,&de,flags);
  Silent(FALSE);
  if (res) {
    "FileFind([%s],%X)=[%s],[%s],%X,%d\n",name,flags,de.full_name+2,de.name,de.attr,de.size;
    Free(de.full_name);
  } else
    "FileFind([%s],%X)=0\n",name,flags;
}

I64 Hash(U8 *b,I64 n)
{
  I64 i,h=0;
  for (i=0;i<n;i++)
    h=(h*33+b[i])&0xFFFFFFFF;
  return h;
}

U0 TRead(U8 *name)
{
  I64 size,attr;
  U8 *b;
  Silent;
  b=FileRead(name,&size,&attr);
  Silent(FALSE);
  if (b) {
    "FileRead([%s])=%d,%X,%X\n",name,size,attr,Hash(b,size);
    Free(b);
  } else
    "FileRead([%s])=0\n",name;
}

U0 TDirFile(U8 *dirname,U8 *name,U8 *ext)
{
  U8 *st=DirFile(dirname,name,ext);
  if (!name) name="";
  if (!ext) ext="";
  if (st)
    "DirFile([%s],[%s],[%s])=[%s]\n",dirname,name,ext,st+2;
  else
    "DirFile([%s],[%s],[%s])=0\n",dirname,name,ext;
  Free(st);
}

U0 TAbs(U8 *name,I64 flags)
{
  U8 *st=FileNameAbs(name,flags);
  "FileNameAbs([%s],%X)=[%s]\n",name,flags,st+2;
  Free(st);
}

U0 TCd(U8 *name,Bool make_dirs)
{
  Bool res;
  Silent;
  res=Cd(name,make_dirs);
  Silent(FALSE);
  "Cd([%s],%d)=%d,[%s]\n",name,make_dirs,res,Fs->cur_dir;
}

U0 TCd2(CDirEntry *tree,U8 *name)
{
  CDirEntry *de=Cd2DirEntry(tree,name);
  if (de)
    "Cd2DirEntry([%s])=[%s]\n",name+2,de->name;
  else
    "Cd2DirEntry([%s])=0\n",name+2;
}

U0 TOpen()
{
  CFile *f;
  I64 i;
  U8 buf[512];
  f=FOpen("Open.BIN","w",3);
  "FBlkWrite(next,2)=%d\n",FBlkWrite(f,do_buf,,2);
  "FBlkWrite(next,2)=%d\n",FBlkWrite(f,do_buf+1024,,2);
  "FBlkWrite(2,1)=%d\n",FBlkWrite(f,do_buf+1024,2,1);
  FClose(f);
  TRead("Open.BIN");
  f=FOpen("Open.BIN","r");
  "FOpen(r)=%d,%d\n",f->max_blk,FSize(f);
  i=FBlkRead(f,buf,1,1); //arguments are evaluated from the right, so not in the print
  "FBlkRead(1,1)=%d,%X\n",i,Hash(buf,512);
  i=FBlkRead(f,buf);
  "FBlkRead(next,1)=%d,%X\n",i,Hash(buf,512);
  "FBlkRead(3,1)=%d\n",FBlkRead(f,buf,3,1);
  "FBlkWrite(0,1)=%d\n",FBlkWrite(f,buf,0,1);
  FClose(f);
  f=FOpen("Nope.BIN","r");
  "FOpen(Nope.BIN)=%d\n",f;
  f=FOpen("A.TXT","w+");
  "FOpen(w+)=%d,%d\n",f->max_blk,FSize(f);
  "FBlkWrite(0,1)=%d\n",FBlkWrite(f,do_buf,0,1);
  "FBlkWrite(1,1)=%d\n",FBlkWrite(f,do_buf,1,1);
  FClose(f);
  TRead("A.TXT");
}

U0 DskOpsRef()
{
  I64 i;
  U8 name[64];
  CDirEntry *tree;
  for (i=0;i<4096;i++)
    do_buf[i]='a'+i*i%7+i/500;
  Silent;
  Drv('D');
  DirMk("T");
  Cd("T");
  FileWrite("A.TXT","hello",5);
  FileWrite("B.DD.Z",do_buf,3000);
  FileWrite("Empty.HC","",0);
  DirMk("Sub");
  FileWrite("Sub/C.HC",do_buf,513);
  FileWrite("Sub/Deep/D.HC.Z",do_buf,100);
  FileWrite("Sub/Deep/E.TXT",do_buf,2000);
  for (i=0;i<12;i++) {
    StrPrint(name,"Many/F%02d.HC",i);
    FileWrite(name,do_buf,i*50);
  }
  CopySingle("A.TXT","Sub/A2.TXT");
  CopySingle("B.DD.Z","B2.DD");
  CopySingle("B2.DD","Sub/B3.DD.Z");
  CopySingle("Sub/C.HC","C2.HC");
  CopySingle("Empty.HC","Sub/Empty2.HC");
  CopySingle("Nope.HC","Sub/Nope2.HC");
  FileWrite("A.TXT","rewritten",9);
  i=Del("Many/F0*.HC;!*5*",FALSE,FALSE,FALSE);
  DirMk("Many/Dir",20);
  Silent(FALSE);
  "Del=%d\n",i;

  TFind("*",0);
  TFind("*",FUF_RECURSE);
  TFind("*",FUF_RECURSE|FUF_JUST_FILES);
  TFind("*",FUF_RECURSE|FUF_FLATTEN_TREE);
  TFind("*",FUF_JUST_DIRS);
  TFind("*",FUF_RECURSE|FUF_JUST_DIRS);
  TFind("*",FUF_JUST_FILES);
  TFind("*.HC*;!C*",FUF_RECURSE|FUF_JUST_FILES);
  TFind("*",FUF_RECURSE|FUF_JUST_FILES|FUF_JUST_TXT);
  TFind("*",FUF_RECURSE|FUF_JUST_FILES|FUF_JUST_SRC);
  TFind("Sub/*.TXT",0);
  TFind("Sub/*.HC;*.TXT",FUF_RECURSE);
  TFind("Sub",0);
  TFind("Sub/Deep",FUF_JUST_FILES);
  TFind("D:/T/Many/*5*",0);
  TFind("/T/Many/Dir",0);
  TFind("A.TXT",FUF_SINGLE);
  TFind("Sub",FUF_SINGLE);
  TFind("Nope",FUF_SINGLE);
  TFind("Nope/*",0);
  TFind("Nope",0);

  TFile("A.TXT",0);
  TFile("B.DD",0);
  TFile("B.DD",FUF_Z_OR_NOT_Z);
  TFile("B.DD.Z",FUF_Z_OR_NOT_Z);
  TFile("B2.DD.Z",FUF_Z_OR_NOT_Z);
  TFile("Sub",FUF_JUST_FILES);
  TFile("Sub",FUF_JUST_DIRS);
  TFile("Sub/Deep/A.TXT",FUF_SCAN_PARENTS);
  TFile("Sub/Deep/B.DD",FUF_SCAN_PARENTS|FUF_Z_OR_NOT_Z);
  TFile("Sub/Deep/Nope",FUF_SCAN_PARENTS);
  TFile("/T/Sub/C.HC",0);
  TFile("D:/T/Sub/../A.TXT",0);
  TFile("Q:/x",0);
  TFile("Sub/Deep",0);
  TFile(".",0);
  TFile("..",0);
  TFile("Many/F05.HC",FUF_JUST_FILES);
  TFile("",0);

  TRead("A.TXT");
  TRead("B.DD");
  TRead("B.DD.Z");
  TRead("B2.DD");
  TRead("B2.DD.Z");
  TRead("Sub/B3.DD");
  TRead("Sub/Deep/D.HC");
  TRead("Sub/Deep/A.TXT");
  TRead("Sub/Deep/B2.DD.Z");
  TRead("Nope");
  TRead("Empty.HC");
  TRead("Sub/Empty2.HC");
  TRead("Many/F11.HC");
  TRead("Sub");

  "IsDir([Sub])=%d\n",IsDir("Sub");
  "IsDir([Sub/Deep])=%d\n",IsDir("Sub/Deep");
  "IsDir([A.TXT])=%d\n",IsDir("A.TXT");
  "IsDir([Nope])=%d\n",IsDir("Nope");
  "IsDir([D:/T])=%d\n",IsDir("D:/T");
  "IsDir([/])=%d\n",IsDir("/");
  "IsDir([Sub/Nope/..])=%d\n",IsDir("Sub/Nope/..");

  TDirFile("Sub/Deep/E.TXT",NULL,NULL);
  TDirFile("Sub/Deep","A","TXT");
  TDirFile("Sub/Deep",NULL,"HC");
  TDirFile("Sub/Deep","C","HC");
  TDirFile("Sub/Deep","Nope",".X");
  TDirFile("Nope/Zip","A","TXT");
  TDirFile("Sub/Deep/E.TXT","B.DD","Z");

  TAbs("B.DD",FUF_Z_OR_NOT_Z);
  TAbs("Sub/Deep/A.TXT",FUF_SCAN_PARENTS);
  TAbs("Nope.X",FUF_Z_OR_NOT_Z);

  TCd("Sub/Deep",FALSE);
  TCd("../Nope",FALSE);
  TCd("/T/Many",FALSE);
  TCd("..",FALSE);
  TCd("NewDir/X",TRUE);
  TCd("../../A.TXT",FALSE);
  TCd("",FALSE);
  TCd("D:/T",FALSE);

  tree=FilesFind("*",FUF_RECURSE);
  TCd2(tree,"D:/T/Sub/Deep/E.TXT");
  TCd2(tree,"D:/T/Sub");
  TCd2(tree,"D:/T/Nope");
  TCd2(tree,"D:/T/Many/Dir");
  TCd2(tree,"D:/T/Sub/Deep/Nope");
  DirTreeDel(tree);

  TOpen;
  TFind("*",FUF_RECURSE);
}

DocMax(1000000); //the terminal keeps few lines otherwise
DskOpsRef;
