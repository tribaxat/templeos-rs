//F64 operators and the points where values convert between F64 and integers.
F64 a=1.5,b=-2.25,c;
I64 i=7;
"%d %d %d %d\n",ToI64(a*100),ToI64(b*100),ToI64((a+b)*100),ToI64((a-b)*100);
"%d %d\n",ToI64(a*b*100),ToI64(a/b*1000);
"%d %d %d\n",ToI64(a*i),ToI64(i/a*1000),ToI64(i+a);
c=i;
"%d\n",ToI64(c*10);
i=a*3;
"%d\n",i;
i=-2.7;
"%d\n",i;
"%d %d %d %d %d %d\n",a<b,a>b,a<=a,a>=b,a==1.5,a!=1.5;
"%d %d\n",a<i,i>a;
c=a; c+=1; c*=2; c-=0.5; c/=2;
"%d\n",ToI64(c*100);
c++; ++c; c--;
"%d\n",ToI64(c*100);
i=10; i+=1.7;
"%d ",i;
i*=1.5;
"%d\n",i;
"%d\n",ToI64(-a*10);
F64 Half(F64 x)
{
  return x/2;
}
I64 Trunc(I64 x)
{
  return x;
}
F64 RetI()
{
  return 7;
}
"%d %d %d %d\n",ToI64(Half(5)*10),ToI64(Half(a)*100),Trunc(3.9),ToI64(RetI*10);
"%d %d %d\n",ToI64(Sqrt(16.0)),ToI64(Abs(-3.5)*10),ToI64(Sqr(3.0));
"%d %d %d\n",ToI64(2`10),ToI64(10`-1*100),ToI64(7.5%2*10);
"%.3f %.3f %.2f\n",a,b,1.0/3;
"%e %g %f\n",12345.678,0.001,2.5;
if (a) "yes ";
if (!c) "no ";
if (a>1 && b<0) "both";
'\n';
