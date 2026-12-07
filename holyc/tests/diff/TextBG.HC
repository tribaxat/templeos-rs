//Copy of GrUpdateTextBG (Adam/Gr/GrScrn.HC:166), which fills the background of each
//text cell with inline assembler on reg variables. Edits: its globals are the tb_
//variables below, Blink is FALSE, the defines of KernelA.HH are their values.
U8 *tb_body=CAlloc(640*480);
U32 *tb_text=CAlloc(80*60*sizeof(U32));
U64 tb_colors[16];
I64 tb_pan_x=0,tb_pan_y=0,tb_hide_col=0,tb_hide_row=0,k;
for (k=0;k<16;k++)
  tb_colors[k]=0x0101010101010101*k;
for (k=0;k<80*60;k++)
  tb_text[k]=(k*7%256)<<8+'A';

U0 TextBG()
{
  I64 reg RSI *dst=tb_body,reg R13 c,row,col,
	num_rows=60,num_cols=80,i,j,cur_ch,
	reg R12 w1=640,w2=-7*w1+8,w3=7*w1,w4=0;
  U32 *src=tb_text;
  Bool blink_flag=FALSE;
  U8 *dst2=dst;

  if (tb_pan_x||tb_hide_col) {
    tb_pan_x=ClampI64(tb_pan_x,-7,7);
    j=AbsI64(tb_pan_x)/8+1;
    num_cols-=j;
    if (tb_pan_x<0) {
      src+=j;
      i=8*j+tb_pan_x;
    } else
      i=tb_pan_x;
    dst2=dst(U8 *)+i;
    w4=j;
    w3+=j*8;

    j*=8;
    dst(U8 *)=tb_body;
    for (row=num_rows*8;row--;) {
      for (col=i;col--;)
	*dst(U8 *)++=0;
      dst(U8 *)+=w1-i-j;
      for (col=j;col--;)
	*dst(U8 *)++=0;
    }
  }
  dst=dst2;

  if (tb_pan_y||tb_hide_row) {
    tb_pan_y=ClampI64(tb_pan_y,-7,7);
    j=AbsI64(tb_pan_y)/8+1;
    num_rows-=j;
    if (tb_pan_y<0) {
      src+=w1/8*j;
      i=w1*(8*j+tb_pan_y);
    } else
      i=w1*tb_pan_y;
    dst2=dst(U8 *)+i;

    j*=w1*8;
    dst(U8 *)=tb_body;
    for (row=i;row--;)
      *dst(U8 *)++=0;
    dst(U8 *)=tb_body+60*80*8*8-j;
    for (row=j;row--;)
      *dst(U8 *)++=0;
  }
  dst=dst2;

  for (row=num_rows;row--;) {
    for (col=num_cols;col--;) {
      cur_ch=*src++;
      if (cur_ch & (0x40000000|0x20000000|0x10000000)) {
	if (cur_ch & 0x40000000)
	  cur_ch.u8[1]=cur_ch.u8[1]^0xFF;
	if (cur_ch & 0x20000000)
	  cur_ch.u8[1]=cur_ch.u8[1]<<4+cur_ch.u8[1]>>4;
	if (cur_ch & 0x10000000 && blink_flag)
	  cur_ch.u8[1]=cur_ch.u8[1]<<4+cur_ch.u8[1]>>4;
      }
      c=tb_colors[cur_ch.u8[1]>>4];
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      ADD	RSI,R12
      MOV	U64 [RSI],R13
      dst(U8 *)+=w2;
    }
    src+=w4;
    dst(U8 *)+=w3;
  }
}

U0 Sum()
{
  I64 i,s=0;
  for (i=0;i<640*480;i++)
    s+=tb_body[i]*(i%251+1);
  "%d
",s;
}
TextBG;
Sum;
