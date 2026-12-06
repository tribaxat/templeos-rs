//switch: ranges, bare cases, no default, lowest case above and below 16, groups.
U0 S1(I64 i)
{
  switch (i) {
    case 1: "one "; break;
    case 2...4: "few "; break;
    case: "five "; break;
    case 7: "seven ";
    case 8: "eight "; break;
    default: "other ";
  }
}
U0 S2(I64 i)
{
  switch (i) {
    case 20: "twenty "; break;
    case 21: "twenty-one "; break;
  }
}
U0 S3(I64 i)
{
  switch (i) {
    case -3: "minus three "; break;
    case 0: "zero "; break;
    case 100: "hundred "; break;
  }
}
U0 S4(I64 i)
{
  switch (i) {
    case 0: "zero ";
    start:
      "[";
      case 1: "one ";
      case 2: "two "; break;
    end:
      "]";
    case 3: "three "; break;
  }
}
U0 S5(I64 i)
{
  switch [i] {
    case 0: "a "; break;
    case 1: "b "; break;
    case 2: "c "; break;
  }
}
I64 i;
for (i=0;i<10;i++) S1(i);
'\n';
for (i=19;i<23;i++) S2(i);
'\n';
for (i=-4;i<2;i++) S3(i);
S3(100); S3(101);
'\n';
for (i=0;i<5;i++) S4(i);
'\n';
for (i=0;i<3;i++) S5(i);
'\n';
