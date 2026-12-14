import { $, failure } from './ui.js';
import { connect, api } from './client.js';

let session, attempt=0;
const status = text => $('#remote-status').textContent=text;
const retry = $('#retry');
async function attach() {
  const id = ++attempt;
  retry.hidden = true;
  session?.disconnect();
  status('Connecting…');
  await connect();
  const {default:RFB} = await import('/novnc/core/rfb.js');
  const end = Date.now()+35000;
  while (Date.now()<end) {
    const state = (await api('status')).desktop;
    if (state==='running') break;
    if (state==='failed') throw new Error('Desktop startup failed. Start it again in the console.');
    status('Starting desktop…');
    await new Promise(resolve=>setTimeout(resolve,700));
  }
  const {ticket} = await api('desktop',{action:'attach'});
  const rfb = new RFB($('#display'), 'ws://'+location.host+'/api/desktop/socket',{
    wsProtocols:['binary',ticket],shared:true
  });
  session = rfb;
  rfb.scaleViewport = true;
  rfb.resizeSession = innerWidth >= 760;
  rfb.background = '#12212f';
  rfb.addEventListener('connect',()=>{
    if (attempt!==id) return;
    status('Connected');
    $('#paste').disabled=false;
    rfb.focus();
  });
  rfb.addEventListener('disconnect',()=>{
    if (attempt!==id) return;
    $('#paste').disabled=true;
    status('Disconnected');
    retry.hidden=false;
  });
}
function start() {
  attach().catch(error=>{status('Unable to connect');failure(error);retry.hidden=false;});
}
$('#paste').onclick=async()=>{
  try {
    const text=await navigator.clipboard.readText();
    if (text.length>64000) throw new Error('Copy a smaller piece of text.');
    session.clipboardPasteFrom(text);
    session.focus();
    status('Copied to desktop clipboard');
  } catch(error) {failure(error);}
};
$('#full').onclick=async()=>{
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await $('#display').requestFullscreen();
  } catch { failure(new Error('Fullscreen is unavailable in this browser.')); }
};
retry.onclick=start;
start();
