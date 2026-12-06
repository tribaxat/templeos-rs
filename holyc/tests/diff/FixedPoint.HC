//Demo/Lectures/FixedPoint.HC with its comments, CPURep, Main and the timing
//removed: only DoIt2 runs.
U0 DoIt2()
{
  I64 i=0x123456789ABCDEF0;
  "i\t\t=%X\n",i;

  "i&0xFFFFFFFF\t=%X\n",i&0xFFFFFFFF;
  "i>>32\t\t=%X\n",i>>32;

  "i.u32[0]\t=%X\n",i.u32[0];
  "i.u32[1]\t=%X\n",i.u32[1];
}

DoIt2;
