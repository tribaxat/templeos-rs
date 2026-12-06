//Prints size and member layout of kernel classes as the running system has them.
//Run with: py -I tools/scripts/tos_ref.py run hcbindgen/tests/ref_layouts.HC
//The output is kept in ref_layouts.txt and checked by reference.rs.
U0 Rep(U8 *name)
{
  CHashClass *c=HashFind(name,Fs->hash_table,HTT_CLASS);
  CMemberLst *m;
  if (!c) {
    "%s missing\n",name;
    return;
  }
  "%s %d\n",name,c->size;
  for (m=c->member_lst_and_root;m;m=m->next)
    " %s %d %d\n",m->str,m->offset,m->size;
}

U0 RepAll()
{
  Rep("CTask");	Rep("CHeapCtrl");	Rep("CBlkDev");	Rep("CDrv");
  Rep("CHashTable");	Rep("CDirEntry");	Rep("CDoc");	Rep("CDocEntry");
  Rep("CJob");	Rep("CCPU");	Rep("CHash");	Rep("CHashClass");
  Rep("CHashFun");	Rep("CMemberLst");	Rep("CDocBin");	Rep("CDC");
  Rep("CCmpCtrl");	Rep("CLexFile");	Rep("CFile");	Rep("CBinFile");
  Rep("CMemUsed");	Rep("CDocEntryBase");	Rep("CIntermediateCode");
  Rep("CKernel");
}

RepAll;
