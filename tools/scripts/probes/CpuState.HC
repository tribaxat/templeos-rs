//Prints the CPU, memory, timer and task set-up of the original kernel as "ref key=value" lines.
//tools/scripts/test_kernel_ref.py compares them with the same lines from the Rust kernel.
asm {
_PROBE_CR0::	MOV_EAX_CR0
	RET
_PROBE_CR3::	MOV_EAX_CR3
	RET
_PROBE_CR4::	MOV_EAX_CR4
	RET
_PROBE_EFER::	MOV	ECX,IA32_EFER
	RDMSR
	RET
_PROBE_CS::	XOR	EAX,EAX
	MOV	AX,CS
	RET
_PROBE_SS::	XOR	EAX,EAX
	MOV	AX,SS
	RET
_PROBE_DS::	XOR	EAX,EAX
	MOV	AX,DS
	RET
_PROBE_ES::	XOR	EAX,EAX
	MOV	AX,ES
	RET
_PROBE_TR::	XOR	EAX,EAX
	STR	AX
	RET
}
_extern _PROBE_CR0 I64 ProbeCR0();
_extern _PROBE_CR3 I64 ProbeCR3();
_extern _PROBE_CR4 I64 ProbeCR4();
_extern _PROBE_EFER I64 ProbeEFER();
_extern _PROBE_CS I64 ProbeCS();
_extern _PROBE_SS I64 ProbeSS();
_extern _PROBE_DS I64 ProbeDS();
_extern _PROBE_ES I64 ProbeES();
_extern _PROBE_TR I64 ProbeTR();

I64 vects[4]={3,13,14,0x40},addrs[4]={0,0x200000,0x7FE00000,0xFEE00000}; //HolyC has no initialised local arrays

U0 Probe()
{
  U64 *g=&sys_gdt,*idt=dev.idt,*pml4=*MEM_PML4(U64 *),*pml3=*MEM_PML3(U64 *);
  I64 i;
  CDateStruct ds;
  "ref cr0=%X\n",ProbeCR0;
  "ref cr3.flags=%X\n",ProbeCR3&0xFFF;
  "ref cr4=%X\n",ProbeCR4;
  "ref efer=%X\n",ProbeEFER&0xFFFFFFFF;
  "ref sel.cs=%X\n",ProbeCS;
  "ref sel.ss=%X\n",ProbeSS;
  "ref sel.ds=%X\n",ProbeDS;
  "ref sel.es=%X\n",ProbeES;
  "ref sel.tr=%X\n",ProbeTR;
  "ref gdt.cs32=%X\n",g[6];
  "ref gdt.cs64=%X\n",g[8];
  "ref gdt.cs64_ring3=%X\n",g[10];
  "ref gdt.ds=%X\n",g[12];
  "ref gdt.ds_ring3=%X\n",g[14];
  "ref gdt.tr.type=%X\n",g[16]>>40&0xFF;
  for (i=0;i<4;i++) //selector and flags of an IDT entry
    "ref idt.%X=%X\n",vects[i],idt[vects[i]*2]>>16&0xFFFFFFFF;
  "ref page_size=%X\n",mem_page_size;
  "ref pml4.flags=%X\n",pml4[0]&0xFDF; //without the accessed bit
  "ref pml3.flags=%X\n",pml3[0]&0xFDF;
  for (i=0;i<4;i++) //without the accessed and dirty bits
    "ref pte.%X=%X\n",addrs[i],*MemPageTable(addrs[i])&~0x60;
  Date2Struct(&ds,Now+local_time_offset); //the CMOS clock as read, without the time zone
  "ref time=%d-%02d-%02d %02d:%02d:%02d\n",ds.year,ds.mon,ds.day_of_mon,ds.hour,ds.min,ds.sec;
  "ref hpet.freq=%d\n",cnts.HPET_freq;
  "ref adam.name=%s\n",adam_task->task_name;
  "ref adam.stk_size=%X\n",adam_task->stk->stk_size;
}

U0 ProbeTaskFn(I64)
{//A task that only waits, so its CTask still holds what Spawn and TaskInit wrote.
  while (TRUE)
    Sleep(100);
}

U0 ProbeTask()
{
  CTask *task=Spawn(&ProbeTaskFn,NULL,"Probe");
  "ref task.name=%s\n",task->task_name;
  "ref task.stk_size=%X\n",task->stk->stk_size;
  "ref task.win=%d %d %d %d\n",task->win_left,task->win_right,task->win_top,task->win_bottom;
  "ref task.win_inhibit=%X\n",task->win_inhibit;
  "ref task.text_attr=%X\n",task->text_attr;
  "ref task.title_src=%d\n",task->title_src;
  "ref task.hash_mask=%X\n",task->hash_table->mask;
  "ref task.parent=%s\n",task->parent_task->task_name;
  Kill(task);
}
Probe;
ProbeTask;

//The original assigns logical core numbers in arrival order. Compare the set of
//hardware IDs instead of assuming its AP order matches MADT order.
U0 ProbeMPCpu(U8 *prefix,I64 i)
{
  CCPU *c=&cpu_structs[i];
  "ref %s.cpu.%d.num=%d\n",prefix,i,c->num;
  "ref %s.cpu.%d.self=%d\n",prefix,i,c->addr==c;
  "ref %s.cpu.%d.tr=%X\n",prefix,i,c->tr;
  "ref %s.cpu.%d.tss_tr=%X\n",prefix,i,c->tss->tr;
  if (!StrCmp(prefix,"mp")) {
    "ref mp.cpu.0.seth=%d\n",c->seth_task!=NULL;
    "ref mp.cpu.0.idle=%d\n",c->idle_task!=NULL;
  }
  "ref %s.apic.%d=1\n",prefix,dev.mp_apic_ids[i];
}

U0 ProbeMP()
{
  I64 i;
  "ref mp.count=%d\n",mp_cnt;
  ProbeMPCpu("mp",0);
  "ref hwmp.count=%d\n",mp_cnt;
  for (i=0;i<mp_cnt;i++)
    ProbeMPCpu("hwmp",i);
}
ProbeMP;
