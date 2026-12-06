//Prints what the date functions of Kernel/KDate.HC and the Print codes %D and %T return
//on the original, as "name(args)=result" lines.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/DateRef.HC
//The output is kept in klib/tests/ref/Date.txt and recomputed by the tests of klib/src/date.rs.
extern I64 Bcd2Bin(U64 b);

I64 ref_years[30]={-8001,-4001,-4000,-3999,-401,-400,-101,-100,-5,-4,-1,0,1,4,5,
  100,101,400,401,1900,2000,2001,2023,2024,2100,4000,4001,8000,8001,5879610};
I64 ref_days[30]={0,1,-1,-365,-366,-367,58,59,60,365,366,730,1460,1461,36524,
  36525,146096,146097,1460969,1460970,730484,730543,730544,738925,739233,
  739250,739598,739615,2147483647,-2147483648};
I64 ref_times[7]={0,1,49710,0x12345678,0x7FFFFFFF,0x80000000,0xFFFFFFFF};

U0 RefD2S(CDate c)
{
  CDateStruct ds;
  Date2Struct(&ds,c);
  "Date2Struct(%d)=%d,%d,%d,%d,%d,%d,%d,%d,%d\n",c,ds.year,ds.mon,
	ds.day_of_mon,ds.day_of_week,ds.hour,ds.min,ds.sec,ds.sec100,ds.sec10000;
}

U0 RefS2D(I64 year,I64 mon,I64 day,I64 hour,I64 minute,I64 sec,
	I64 sec100,I64 sec10000)
{
  CDateStruct ds;
  MemSet(&ds,0,sizeof(CDateStruct));
  ds.year=year;
  ds.mon=mon;
  ds.day_of_mon=day;
  ds.hour=hour;
  ds.min=minute;
  ds.sec=sec;
  ds.sec100=sec100;
  ds.sec10000=sec10000;
  "Struct2Date(%d,%d,%d,%d,%d,%d,%d,%d)=%d\n",year,mon,day,hour,minute,sec,
	sec100,sec10000,Struct2Date(&ds);
}

U0 RefPrint(U8 *code,CDate c,I64 offset)
{
  U8 fmt[32];
  StrPrint(fmt,"[%%%s]",code);
  "Print(%s,%d,%d)=",code,c,offset;
  local_time_offset=offset;
  Print(fmt,c);
  local_time_offset=0;
  "\n";
}

U0 RefDate()
{
  I64 i,j;
  for (i=0;i<30;i++)
    "YearStartDate(%d)=%d\n",ref_years[i],YearStartDate(ref_years[i]);
  for (i=0;i<30;i++) {
    j=ref_days[i];
    "DayOfWeek(%d)=%d\n",j,DayOfWeek(j);
    "FirstDayOfMon(%d)=%d\n",j,FirstDayOfMon(j);
    "LastDayOfMon(%d)=%d\n",j,LastDayOfMon(j);
    "FirstDayOfYear(%d)=%d\n",j,FirstDayOfYear(j);
    "LastDayOfYear(%d)=%d\n",j,LastDayOfYear(j);
    RefD2S(j<<32);
  }
  for (i=20;i<26;i++)
    for (j=0;j<7;j++)
      RefD2S(ref_days[i]<<32+ref_times[j]);
  RefD2S(-1);
  RefD2S(0x7FFFFFFFFFFFFFFF);
  RefD2S(0x8000000000000000);
  for (i=0;i<=24;i++) //months 0 and 13 to 24 read outside the common-year table
    RefS2D(2023,i,15,12,0,0,0,0);
  for (i=0;i<=12;i++) //month 0 reads before the leap-year table
    RefS2D(2024,i,1,0,0,0,0,0);
  RefS2D(2024,2,29,23,59,59,99,99);
  RefS2D(2023,2,29,0,0,1,0,0);
  RefS2D(2023,12,0,0,0,0,0,1);
  RefS2D(2023,1,255,0,0,0,1,0);
  RefS2D(2023,6,15,255,255,255,255,255);
  RefS2D(2023,6,15,24,0,0,0,0);
  RefS2D(0,1,1,0,0,0,0,0);
  RefS2D(-1,12,31,6,30,0,0,0);
  RefS2D(1,1,1,0,1,0,0,0);
  RefS2D(1900,3,1,1,0,0,0,0);
  RefS2D(2000,3,1,0,0,0,0,0);
  RefS2D(4000,3,1,0,0,0,0,0);
  RefS2D(-2000,7,4,0,0,0,0,0);
  RefS2D(5879610,6,1,0,0,0,0,0);
  RefS2D(-5879610,6,1,0,0,0,0,0);
  for (i=0;i<=0x99;i+=0x11)
    "Bcd2Bin(%d)=%d\n",i,Bcd2Bin(i);
  "Bcd2Bin(%d)=%d\n",0x1234567890123456,Bcd2Bin(0x1234567890123456);
  "Bcd2Bin(%d)=%d\n",0xAF,Bcd2Bin(0xAF);
  "Bcd2Bin(%d)=%d\n",-1,Bcd2Bin(-1);
  for (i=20;i<27;i++) {
    j=ref_days[i]<<32+ref_times[i-20];
    RefPrint("D",j,0);
    RefPrint("T",j,0);
    RefPrint("D",j,-7*60*60*CDATE_FREQ);
    RefPrint("T",j,-7*60*60*CDATE_FREQ);
    RefPrint("T",j,13*60*60*CDATE_FREQ);
  }
  j=739233<<32+0x12345678;
  RefPrint("12D",j,0);
  RefPrint("-12D",j,0);
  RefPrint("12T",j,0);
  RefPrint("-12T",j,0);
  RefPrint("3tD",j,0);
  RefPrint("-5tT",j,0);
  RefPrint("012D",j,0);
  RefPrint("D",0,0);
  RefPrint("T",0,0);
  RefPrint("D",-1,0);
  RefPrint("T",-1,0);
  RefPrint("D",(-400)<<32,0);
  RefPrint("D",(-3700)<<32,0);
  RefPrint("D",(-36000)<<32,0);
  RefPrint("D",0x7FFFFFFFFFFFFFFF,0);
  RefPrint("T",0x7FFFFFFFFFFFFFFF,0);
  RefPrint("D",0x8000000000000000,0);
}

RefDate;
