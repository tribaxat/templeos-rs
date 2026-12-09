//lock{} puts LOCK prefixes on increments, decrements and the assignment operators of
//Demo/MagicPairs.HC and Demo/Templates/MultiCore1.HC (Demo/MultiCore/Lock.HC).
I64 g64;
I32 g32;
I16 g16;
U8 g8;
I64 arr[4];
I64 *gp;
U8 u8;

U0 Main()
{
  I64 i,n=5;
  g64=10;
  g32=-3;
  g16=300;
  g8=250;
  for (i=0;i<1000;i++)
    lock {g64++;g32--;}
  lock
    g16++;
  for (i=0;i<10;i++)
    lock g8++;
  arr[1]=7;
  arr[2]=7;
  gp=arr;
  lock gp++;
  lock {arr[1]++;arr[2]--;}
  "%d %d %d %d\n",g64,g32,g16,g8;
  "%d %d %d\n",gp-arr,arr[1],arr[2];
  u8=255;
  lock u8++;
  lock u8--;
  lock u8--;
  "%d\n",u8;
  //The original gives an invalid instruction for += and -= of narrower variables.
  lock {g64+=n;}
  lock {g64-=2;}
  lock {g16|=0x1000;arr[1]^=3;arr[2]&=4;}
  lock gp+=2;
  "%d %d %d %d %d %d %d\n",g64,g32,g8,g16,arr[1],arr[2],gp-arr;
}

Main;
