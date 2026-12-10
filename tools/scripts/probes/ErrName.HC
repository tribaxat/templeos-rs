//The file name compile errors show (#266), read through __FILE__, which reads the
//same CLexFile as LexPutPos (KernelA.HH:2041, Compiler/CExcept.HC:50). ExePutS and
//ExePutS2 name their text after filename, made absolute; ExeFile after name as given,
//without its default extension (Compiler/CMain.HC:617); #define bodies and #exe blocks
//~/Tmp.DD.Z while they are read (Compiler/Lex.HC:300). Names are printed without the
//drive and the current directory, which the port lays out differently.
//test_jobs.HC prints the same "errname:" line on the port.
U8 *EnRel(U8 *n)
{
  I64 l=StrLen(Fs->cur_dir);
  if (n[1]==':') n+=2;
  if (!StrNCmp(n,Fs->cur_dir,l)) {
    n+=l;
    if (*n=='/') n++;
  }
  return n;
}
U8 *en_p,*en_2,*en_f,*en_e,*en_d,*en="U8 *en_f=__FILE__";
FileWrite("EnF.HC",en,StrLen(en));
ExePutS("en_p=__FILE__;","EnX.HC");
ExePutS2("en_2=__FILE__;","EnY.HC");
ExeFile("EnF");
ExePutS("en_e=#exe{StreamPrint(\"__FILE__ \");};","EnE.HC");
ExePutS("#define EN_D __FILE__ \nen_d=EN_D;","EnD.HC");
"errname:%s %s %s %s %s\n",EnRel(en_p),EnRel(en_2),EnRel(en_f),en_e,en_d;
