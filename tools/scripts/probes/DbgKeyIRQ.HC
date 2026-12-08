// Real keyboard IRQ fixture, driven by test_debugkey.py --irq.
I64 g8_first_d=-1,g8_next_calls=0,g8_stop=0;
U0 G8Mark(U8 *st)
{
#ifdef DBGKEY_PORT
  RawPrint(0,"%s",st);
#else
  while (*st) OutU8(0xE9,*st++);
#endif
}
U0 G8Next()
{
  g8_first_d=0;
  g8_next_calls++;
  g8_stop=1;
  G8Mark("g8 next\n");
}
U0 dG8Next()
{
  g8_first_d=1;
  g8_next_calls++;
  g8_stop=1;
  G8Mark("g8 next\n");
}
U0 G8IRQ()
{
  I64 i=0,stale=FlushMsgs;
  G8Mark("g8 ready\n");
  // Match Demo/DbgDemo.HC's printing loop, retaining a finite return condition.
  while (!g8_stop)
    if (!(i++%2000000)) ".";
#ifdef DBGKEY_PORT
  RawPrint(0,"\nref dbgkey.irq.preexisting_msgs=%d\n",stale);
  RawPrint(0,"ref dbgkey.irq.first_d=%d\n",g8_first_d);
  RawPrint(0,"ref dbgkey.irq.next_calls=%d\n",g8_next_calls);
  RawPrint(0,"ref dbgkey.irq.returned=1\n");
#else
  "\nref dbgkey.irq.preexisting_msgs=%d\n",stale;
  "ref dbgkey.irq.first_d=%d\n",g8_first_d;
  "ref dbgkey.irq.next_calls=%d\n",g8_next_calls;
  "ref dbgkey.irq.returned=1\n";
#endif
}
G8IRQ;
