//ExePutS, ExePrint and ExeFile catch 'Compiler' and 'Break' and return 0
//(Compiler/CMain.HC:589-594); other exceptions pass, and ExePutS2 throws.
//test_jobs.HC prints the same "execatch:" line on the port.
U8 *ec="I64 EcBad( {\n";
FileWrite("EcBad.HC",ec,StrLen(ec));
I64 ec_f=ExeFile("EcBad.HC"),ec_m=ExeFile("EcNone.HC"),ec_p=ExePutS("I64 ( ;"),
    ec_b=ExePutS("Break;"),ec_r=ExePrint("1+%d;",2),ec_q=ExePrint("Break;"),ec_o=0,ec_2=0;
try ExePutS("throw('EcFoo');"); catch {ec_o=Fs->except_ch; Fs->catch_except=TRUE;}
try ExePutS2("I64 ( ;"); catch {ec_2=Fs->except_ch; Fs->catch_except=TRUE;}
"execatch:%d %d %d %d %d %d %c %c\n",ec_f,ec_m,ec_p,ec_b,ec_r,ec_q,ec_o,ec_2;
