//F64 rules confirmed on the reference machine, Track-D-Back-End.md section 3.
F64 a=1.5,f;
U64 big=0x8000000000000000;
"%d %d\n",ToI64(0`0),ToI64((-2.0)`3);
"%d %d\n",ToI64(-7.5%2.0*10),ToI64(7.5%-2.0*10);
f=big;
"%d\n",f<0;
"%d %d\n",ToI64(2.7),ToI64(-2.7);
I64 k=5(F64)(I64);
"%d\n",k;
"%d %d\n",1.5==1.5,a==a;
"%X %X\n",a|0,a&-1;
"%d\n",a;
k=a;
"%d\n",k;
