//Prints results of the functions of Kernel/KMathA.HC and Kernel/KMathB.HC as
//"name(args)=results" lines. Every number is the 64-bit pattern in hex, floats included.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/MathRef.HC
//The output is kept in klib/tests/ref/Math.txt and checked by the tests of klib/src/math.rs.
F64 B(I64 i)
{
  F64 *p=&i;
  return *p;
}

I64 X(F64 d)
{
  I64 *p=&d;
  return *p;
}

#define MR_VALS	28
I64 mr_vals[MR_VALS]={
  0,0x8000000000000000,0x3FF0000000000000,0xBFF0000000000000, //0 -0 1 -1
  0x3FE0000000000000,0xBFE0000000000000,0x3FF8000000000000,0xBFF8000000000000, //0.5 -0.5 1.5 -1.5
  0x4004000000000000,0xC004000000000000,0x4008000000000000,0xC008000000000000, //2.5 -2.5 3 -3
  0x400921FB54442D18,0x3FB999999999999A,0x405EDD2F1A9FBE77,0xC05EDD2F1A9FBE77, //pi 0.1 123.456 -123.456
  0x4202A05F20000000,0xC202A05F20000000,0x7E37E43C8800759C,0x01A56E1FC2F8F359, //1e10 -1e10 1e300 1e-300
  0x43E0000000000000,0xC3E0000000000001,0x7FEFFFFFFFFFFFFF,0x0000000000000001, //2`63 -2`63- max denormal
  0x7FF0000000000000,0xFFF0000000000000,0x7FF8000000000000,0x4024000000000000}; //inf -inf nan 10

#define MR_PAIRS 14
I64 mr_pairs[MR_PAIRS]={
  0,0x8000000000000000,0x3FF0000000000000,0xBFF0000000000000,
  0x3FE0000000000000,0x4000000000000000,0xC000000000000000,0x4008000000000000,
  0xC008000000000000,0x4004000000000000,0xC004000000000000,0x3FB999999999999A,
  0x405EDD2F1A9FBE77,0x7FF8000000000000}; //0 -0 1 -1 0.5 2 -2 3 -3 2.5 -2.5 0.1 123.456 nan

#define MR_VECS	8
F64 mr_vecs[MR_VECS*3]={
  0.0,0.0,0.0,		1.0,2.0,3.0,
  -4.0,5.5,-6.25,	0.1,0.7,-0.3,
  1e-3,3.14159,2.71828,	1e150,-2e150,3e150,
  123.456,-0.001,1e10,	3.0,4.0,0.0};

#define MR_INTS	13
I64 mr_ints[MR_INTS]={0,1,7,8,9,-1,-7,-8,-9,100,
  0x7FFFFFFFFFFFFFFF,0x8000000000000000,0xFFFFFFFFFFFFFFF0};
#define MR_TOS	6
I64 mr_tos[MR_TOS]={1,3,8,-3,10,0x1000};

#define MR_SEEDS 4
I64 mr_seeds[MR_SEEDS]={1,0x123456789ABCDEF,-1,0x8000000000000000};

U0 PV(CD3 *d)
{
  "%016X,%016X,%016X",X(d->x),X(d->y),X(d->z);
}

U0 P3(U8 *name,CD3 *a,CD3 *b,CD3 *r)
{//Two vector arguments, a vector result
  "%s(",name;
  PV(a);
  ",";
  PV(b);
  ")=";
  PV(r);
  "\n";
}

U0 P3S(U8 *name,CD3 *a,F64 s,CD3 *r)
{//A vector and a scalar argument, a vector result
  "%s(",name;
  PV(a);
  ",%016X)=",X(s);
  PV(r);
  "\n";
}

U0 PS(U8 *name,CD3 *a,CD3 *b,F64 r)
{//Two vector arguments, a scalar result
  "%s(",name;
  PV(a);
  ",";
  PV(b);
  ")=%016X\n",X(r);
}

U0 Vecs()
{
  I64 i,j,k;
  CD3 *a,*b,r;
  F64 s;
  for (i=0;i<MR_VECS;i++) {
    a=&mr_vecs[i*3];
    "D3Norm(";	PV(a);	")=%016X\n",X(D3Norm(a));
    "D3NormSqr(";	PV(a);	")=%016X\n",X(D3NormSqr(a));
    D3Copy(&r,a);	D3Unit(&r);
    "D3Unit(";	PV(a);	")=";	PV(&r);	"\n";
    D3Equ(&r,1.0,2.0,3.0);	D3Copy(&r,a);
    "D3Copy(";	PV(a);	")=";	PV(&r);	"\n";
    D3Equ(&r,a->z,a->x,a->y);
    "D3Equ(%016X,%016X,%016X)=",X(a->z),X(a->x),X(a->y);	PV(&r);	"\n";
    D3Copy(&r,a);	D3Zero(&r);
    "D3Zero(";	PV(a);	")=";	PV(&r);	"\n";
    for (k=0;k<4;k++) {
      s=B(mr_vals[9+k*4]); //-2.5 0.1 -1e10 -2`63-
      if (!k) s=0.0;
      D3Mul(&r,s,a);		P3S("D3Mul",a,s,&r);
      D3Div(&r,a,s);		P3S("D3Div",a,s,&r);
      D3Copy(&r,a);	D3MulEqu(&r,s);	P3S("D3MulEqu",a,s,&r);
      D3Copy(&r,a);	D3DivEqu(&r,s);	P3S("D3DivEqu",a,s,&r);
    }
    for (j=0;j<MR_VECS;j++) {
      b=&mr_vecs[j*3];
      PS("D3Dist",a,b,D3Dist(a,b));
      PS("D3DistSqr",a,b,D3DistSqr(a,b));
      PS("D3Dot",a,b,D3Dot(a,b));
      D3Cross(&r,a,b);	P3("D3Cross",a,b,&r);
      D3Add(&r,a,b);	P3("D3Add",a,b,&r);
      D3Sub(&r,a,b);	P3("D3Sub",a,b,&r);
      D3Copy(&r,a);	D3AddEqu(&r,b);	P3("D3AddEqu",a,b,&r);
      D3Copy(&r,a);	D3SubEqu(&r,b);	P3("D3SubEqu",a,b,&r);
    }
  }
  a=&mr_vecs[6];	b=&mr_vecs[9]; //the product overwrites its first, then its second factor
  D3Copy(&r,a);	D3Cross(&r,&r,b);	P3("D3CrossA",a,b,&r);
  D3Copy(&r,b);	D3Cross(&r,a,&r);	P3("D3CrossB",a,b,&r);
}

U0 Floats()
{
  I64 i,j,k;
  F64 d,e,f;
  for (i=0;i<MR_VALS;i++) {
    d=B(mr_vals[i]);
    "Sqr(%016X)=%016X\n",mr_vals[i],X(Sqr(d));
    "Sign(%016X)=%016X\n",mr_vals[i],X(Sign(d));
    "Trunc(%016X)=%016X\n",mr_vals[i],X(Trunc(d));
    "Exp(%016X)=%016X\n",mr_vals[i],X(Exp(d));
    "Log2(%016X)=%016X\n",mr_vals[i],X(Log2(d));
    "Ln(%016X)=%016X\n",mr_vals[i],X(Ln(d));
    for (j=0;j<MR_PAIRS;j++) {
      e=B(mr_pairs[j]);
      "Arg(%016X,%016X)=%016X\n",mr_vals[i],mr_pairs[j],X(Arg(d,e));
      "Pow(%016X,%016X)=%016X\n",mr_vals[i],mr_pairs[j],X(Pow(d,e));
      "Pow(%016X,%016X)=%016X\n",mr_pairs[j],mr_vals[i],X(Pow(e,d));
      "Min(%016X,%016X)=%016X\n",mr_vals[i],mr_pairs[j],X(Min(d,e));
      "Max(%016X,%016X)=%016X\n",mr_vals[i],mr_pairs[j],X(Max(d,e));
      "Min(%016X,%016X)=%016X\n",mr_pairs[j],mr_vals[i],X(Min(e,d));
      "Max(%016X,%016X)=%016X\n",mr_pairs[j],mr_vals[i],X(Max(e,d));
    }
  }
  for (i=0;i<MR_PAIRS;i++)
    for (j=0;j<MR_PAIRS;j+=3)
      for (k=1;k<MR_PAIRS;k+=4) {
	d=B(mr_pairs[i]);	e=B(mr_pairs[j]);	f=B(mr_pairs[k]);
	"Clamp(%016X,%016X,%016X)=%016X\n",mr_pairs[i],mr_pairs[j],mr_pairs[k],X(Clamp(d,e,f));
      }
}

U0 Ints()
{
  I64 i,j,n,t;
  for (i=0;i<MR_INTS;i++)
    for (j=0;j<MR_TOS;j++) {
      n=mr_ints[i];	t=mr_tos[j];
      "FloorU64(%X,%X)=%X\n",n,t,FloorU64(n,t);
      "CeilU64(%X,%X)=%X\n",n,t,CeilU64(n,t);
      "RoundI64(%X,%X)=%X\n",n,t,RoundI64(n,t);
      "CeilI64(%X,%X)=%X\n",n,t,CeilI64(n,t);
    }
}

U0 Rands()
{//Seed() with a value sets TASKf_NONTIMER_RAND, so no time stamp enters
  I64 i,j,s,r,old=Fs->rand_seed;
  Bool timer=!Bt(&Fs->task_flags,TASKf_NONTIMER_RAND);
  for (i=0;i<MR_SEEDS;i++) {
    r=Seed(mr_seeds[i]);
    "Seed(%X)=%X,%X,%X\n",mr_seeds[i],r,Fs->rand_seed,Bt(&Fs->task_flags,TASKf_NONTIMER_RAND);
    for (j=0;j<12;j++) {
      s=Fs->rand_seed;	r=RandI16;	"RandI16(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=RandU16;	"RandU16(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=RandI32;	"RandI32(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=RandU32;	"RandU32(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=RandI64;	"RandI64(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=RandU64;	"RandU64(%X)=%X,%X\n",s,r,Fs->rand_seed;
      s=Fs->rand_seed;	r=X(Rand);	"Rand(%X)=%X,%X\n",s,r,Fs->rand_seed;
    }
  }
  Seed;
  "Seed0()=%X\n",Bt(&Fs->task_flags,TASKf_NONTIMER_RAND);
  if (!timer)
    Seed(old);
}

U0 Cw()
{
  I64 cw=Fstcw,sw;
  Fldcw(cw|0xC00);
  "Fldcw(%X)=%X\n",cw|0xC00,Fstcw;
  Fldcw(cw);
  "Fstcw()=%X\n",Fstcw;
  Fclex;
  sw=Fstsw;
  "Fstsw()=%X\n",sw&0xFF;
}

DocMax(1000000); //the terminal keeps few lines otherwise
Cw;
Vecs;
Floats;
Ints;
Rands;
