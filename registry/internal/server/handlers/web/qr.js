// ── Inline QR Code fallback ────────────────────────────────────────────────
// Tiny QR code generator so 2FA setup works even without CDN access.
// Only used if the CDN qrcode lib fails to load.
(function(){
if(typeof QRCode!=='undefined')return; // CDN loaded fine
const EC_L=1;
function makeQR(data){
  const mode=4,version=getMinVersion(data);
  const size=version*4+17,modules=Array.from({length:size},()=>new Uint8Array(size));
  const reserved=Array.from({length:size},()=>new Uint8Array(size));
  fillFinder(modules,reserved,0,0);fillFinder(modules,reserved,size-7,0);fillFinder(modules,reserved,0,size-7);
  fillTiming(modules,reserved,size);
  if(version>=2)fillAlignment(modules,reserved,version,size);
  reserveFormatBits(reserved,size);
  if(version>=7)reserveVersionBits(reserved,size);
  const bits=encodeBits(data,version);
  placeBits(modules,reserved,size,bits);
  const mask=applyBestMask(modules,reserved,size);
  writeFormatBits(modules,size,EC_L,mask);
  if(version>=7)writeVersionBits(modules,size,version);
  return{modules,size};
}
function getMinVersion(d){for(let v=1;v<=40;v++){const cap=getDataCap(v);if(d.length<=cap)return v;}return 40;}
function getDataCap(v){
  const totalBits=getDataCodewords(v)*8;
  const headerBits=4+(v<10?8:16);
  return Math.floor((totalBits-headerBits)/8);
}
function getDataCodewords(v){
  // Simplified for EC level L
  const totalCW=getTotalCodewords(v);
  const ecCW=getECCodewords(v);
  return totalCW-ecCW;
}
function getTotalCodewords(v){const s=v*4+17;return Math.floor((s*s-64*3-31-2*(s-16)-(v>=2?25*getAlignCount(v)-10:0)-(v>=7?36:0)+1)/8);}
function getECCodewords(v){
  const ecTable=[0,7,10,15,20,26,18,20,24,30,18,20,24,26,30,22,24,28,30,28,28,28,28,30,30,26,28,30,30,30,30,30,30,30,30,30,30,30,30,30,30];
  return ecTable[v]*getNumBlocks(v);
}
function getNumBlocks(v){
  const t=[0,1,1,1,1,1,2,2,2,2,4,4,4,4,4,6,6,6,6,7,8,8,9,9,10,12,12,12,13,14,15,16,17,18,19,19,20,21,22,24,25];
  return t[v]||1;
}
function getAlignCount(v){if(v<2)return 0;return Math.floor(v/7)+2;}
function getAlignPositions(v){
  if(v<2)return[];
  const cnt=getAlignCount(v);
  const first=6,last=v*4+10;
  if(cnt===2)return[first,last];
  const step=Math.ceil((last-first)/(cnt-1));
  const adj=step%2===0?step:step;
  const pos=[first];
  for(let i=cnt-2;i>=1;i--)pos.push(last-i*adj);
  pos.push(last);
  return pos;
}
function fillFinder(m,r,row,col){
  for(let dr=-1;dr<=7;dr++)for(let dc=-1;dc<=7;dc++){
    const rr=row+dr,cc=col+dc;
    if(rr<0||rr>=m.length||cc<0||cc>=m.length)continue;
    const inOuter=(dr===0||dr===6)&&dc>=0&&dc<=6||(dc===0||dc===6)&&dr>=0&&dr<=6;
    const inInner=dr>=2&&dr<=4&&dc>=2&&dc<=4;
    m[rr][cc]=(inOuter||inInner)?1:0;
    r[rr][cc]=1;
  }
}
function fillTiming(m,r,s){for(let i=8;i<s-8;i++){m[6][i]=m[6][i]||(i%2===0?1:0);r[6][i]=1;m[i][6]=m[i][6]||(i%2===0?1:0);r[i][6]=1;}}
function fillAlignment(m,r,v,s){
  const pos=getAlignPositions(v);
  for(const row of pos)for(const col of pos){
    if((row<9&&col<9)||(row<9&&col>s-9)||(row>s-9&&col<9))continue;
    for(let dr=-2;dr<=2;dr++)for(let dc=-2;dc<=2;dc++){
      const rr=row+dr,cc=col+dc;
      if(rr<0||rr>=s||cc<0||cc>=s)continue;
      m[rr][cc]=(Math.abs(dr)===2||Math.abs(dc)===2||(!dr&&!dc))?1:0;
      r[rr][cc]=1;
    }
  }
}
function reserveFormatBits(r,s){for(let i=0;i<8;i++){r[8][i]=1;r[8][s-1-i]=1;r[i][8]=1;r[s-1-i][8]=1;}r[8][8]=1;}
function reserveVersionBits(r,s){for(let i=0;i<6;i++)for(let j=0;j<3;j++){r[i][s-11+j]=1;r[s-11+j][i]=1;}}
function encodeBits(data,v){
  const bits=[];
  function push(val,len){for(let i=len-1;i>=0;i--)bits.push((val>>i)&1);}
  push(4,4); // byte mode
  push(data.length,v<10?8:16);
  for(let i=0;i<data.length;i++)push(data.charCodeAt(i),8);
  push(0,4); // terminator
  while(bits.length%8)bits.push(0);
  const dataCW=getDataCodewords(v);
  while(bits.length<dataCW*8){bits.push(1,1,1,0,1,1,0,0);bits.push(0,0,0,1,0,0,0,1);}
  bits.length=dataCW*8;
  const codewords=[];for(let i=0;i<bits.length;i+=8)codewords.push(bits.slice(i,i+8).reduce((a,b)=>(a<<1)|b,0));
  const numBlocks=getNumBlocks(v);
  const ecPerBlock=getECCodewords(v)/numBlocks;
  const totalCW=getTotalCodewords(v);
  const shortSize=Math.floor(dataCW/numBlocks);
  const longBlocks=dataCW%numBlocks;
  const blocks=[];let offset=0;
  for(let i=0;i<numBlocks;i++){
    const sz=(i<numBlocks-longBlocks)?shortSize:shortSize+1;
    blocks.push(codewords.slice(offset,offset+sz));
    offset+=sz;
  }
  const ecBlocks=blocks.map(b=>reedSolomon(b,ecPerBlock));
  const result=[];
  const maxData=shortSize+(longBlocks>0?1:0);
  for(let i=0;i<maxData;i++)for(const b of blocks)if(i<b.length)result.push(b[i]);
  for(let i=0;i<ecPerBlock;i++)for(const b of ecBlocks)if(i<b.length)result.push(b[i]);
  const totalBits=totalCW*8;
  const out=[];for(const byte of result)for(let i=7;i>=0;i--)out.push((byte>>i)&1);
  while(out.length<totalBits)out.push(0);
  return out;
}
function reedSolomon(data,ecLen){
  const gen=rsGenPoly(ecLen);
  const result=new Uint8Array(ecLen);
  for(const b of data){
    const lead=b^result[0];
    for(let i=0;i<ecLen-1;i++)result[i]=result[i+1]^gfMul(gen[i+1],lead);
    result[ecLen-1]=gfMul(gen[ecLen],lead);
  }
  return Array.from(result);
}
const GF_EXP=new Uint8Array(512),GF_LOG=new Uint8Array(256);
(function(){let x=1;for(let i=0;i<255;i++){GF_EXP[i]=x;GF_LOG[x]=i;x<<=1;if(x>=256)x^=0x11d;}for(let i=255;i<512;i++)GF_EXP[i]=GF_EXP[i-255];})();
function gfMul(a,b){if(!a||!b)return 0;return GF_EXP[GF_LOG[a]+GF_LOG[b]];}
function rsGenPoly(n){
  let g=[1];
  for(let i=0;i<n;i++){
    const ng=new Array(g.length+1).fill(0);
    for(let j=0;j<g.length;j++){ng[j]^=g[j];ng[j+1]^=gfMul(g[j],GF_EXP[i]);}
    g=ng;
  }
  return g;
}
function placeBits(m,r,s,bits){
  let idx=0,upward=true;
  for(let col=s-1;col>=1;col-=2){
    if(col===6)col=5;
    const rows=upward?range(s-1,-1):range(0,s);
    for(const row of rows)for(const dc of[0,-1]){
      const c=col+dc;if(c<0)continue;
      if(!r[row][c]&&idx<bits.length)m[row][c]=bits[idx++];
    }
    upward=!upward;
  }
}
function range(a,b){const r=[];if(a>b)for(let i=a;i>b;i--)r.push(i);else for(let i=a;i<b;i++)r.push(i);return r;}
function applyBestMask(m,r,s){
  let best=-1,bestPen=Infinity;
  for(let mask=0;mask<8;mask++){
    const copy=m.map(row=>new Uint8Array(row));
    applyMask(copy,r,s,mask);
    const pen=penalty(copy,s);
    if(pen<bestPen){bestPen=pen;best=mask;}
  }
  applyMask(m,r,s,best);
  return best;
}
function applyMask(m,r,s,mask){
  for(let row=0;row<s;row++)for(let col=0;col<s;col++){
    if(r[row][col])continue;
    let flip=false;
    switch(mask){
      case 0:flip=(row+col)%2===0;break;case 1:flip=row%2===0;break;
      case 2:flip=col%3===0;break;case 3:flip=(row+col)%3===0;break;
      case 4:flip=(Math.floor(row/2)+Math.floor(col/3))%2===0;break;
      case 5:flip=(row*col)%2+(row*col)%3===0;break;
      case 6:flip=((row*col)%2+(row*col)%3)%2===0;break;
      case 7:flip=((row+col)%2+(row*col)%3)%2===0;break;
    }
    if(flip)m[row][col]^=1;
  }
}
function penalty(m,s){let p=0;
  for(let r=0;r<s;r++){let c=0,last=-1;for(let i=0;i<s;i++){if(m[r][i]===last)c++;else{if(c>=5)p+=c-2;c=1;last=m[r][i];}};if(c>=5)p+=c-2;}
  for(let c=0;c<s;c++){let cnt=0,last=-1;for(let i=0;i<s;i++){if(m[i][c]===last)cnt++;else{if(cnt>=5)p+=cnt-2;cnt=1;last=m[i][c];}};if(cnt>=5)p+=cnt-2;}
  for(let r=0;r<s-1;r++)for(let c=0;c<s-1;c++){const v=m[r][c];if(v===m[r][c+1]&&v===m[r+1][c]&&v===m[r+1][c+1])p+=3;}
  return p;
}
function writeFormatBits(m,s,ecl,mask){
  const data=(ecl<<3)|mask;let rem=data;
  for(let i=0;i<10;i++)rem=(rem<<1)^((rem>>9)*0x537);
  const bits=((data<<10)|rem)^0x5412;
  for(let i=0;i<6;i++)m[8][i]=(bits>>i)&1;
  m[8][7]=(bits>>6)&1;m[8][8]=(bits>>7)&1;m[7][8]=(bits>>8)&1;
  for(let i=0;i<6;i++)m[5-i][8]=(bits>>(9+i))&1;
  for(let i=0;i<8;i++)m[s-1-i][8]=(bits>>i)&1;
  for(let i=0;i<7;i++)m[8][s-7+i]=(bits>>(8+i)&15>14?14:8+i)&1;
  // Simplified: re-place properly
  for(let i=0;i<7;i++)m[8][s-1-i]=(bits>>i)&1;
  for(let i=0;i<8;i++)m[s-1-i][8]=(bits>>i)&1;
  m[s-8][8]=1; // always dark
  // Horizontal near top-left
  let idx=0;
  for(let i=0;i<=5;i++){m[8][i]=(bits>>idx)&1;idx++;}
  m[8][7]=(bits>>idx)&1;idx++;m[8][8]=(bits>>idx)&1;idx++;m[7][8]=(bits>>idx)&1;idx++;
  for(let i=5;i>=0;i--){m[i][8]=(bits>>idx)&1;idx++;}
  // Horizontal near top-right & vertical near bottom-left
  idx=0;
  for(let i=0;i<=7;i++){m[s-1-i][8]=(bits>>idx)&1;idx++;}
  idx=0;
  for(let i=7;i>=1;i--){m[8][s-i]=(bits>>idx)&1;idx++;}
  m[s-8][8]=1;
}
function writeVersionBits(m,s,v){
  let rem=v;for(let i=0;i<12;i++)rem=(rem<<1)^((rem>>11)*0x1F25);
  const bits=(v<<12)|rem;
  for(let i=0;i<18;i++){const b=(bits>>i)&1;m[Math.floor(i/3)][s-11+(i%3)]=b;m[s-11+(i%3)][Math.floor(i/3)]=b;}
}
// Public API matching qrcode lib's QRCode.toCanvas
window.QRCode={toCanvas:function(canvas,text,opts){
  opts=opts||{};const w=opts.width||200;
  const{modules:mod,size}=makeQR(text);
  const scale=Math.floor(w/size)||1;const realW=size*scale;
  canvas.width=realW;canvas.height=realW;
  const ctx=canvas.getContext('2d');
  const dark=(opts.color&&opts.color.dark)||'#000';
  const light=(opts.color&&opts.color.light)||'#fff';
  ctx.fillStyle=light;ctx.fillRect(0,0,realW,realW);
  ctx.fillStyle=dark;
  for(let r=0;r<size;r++)for(let c=0;c<size;c++)if(mod[r][c])ctx.fillRect(c*scale,r*scale,scale,scale);
}};
})();
