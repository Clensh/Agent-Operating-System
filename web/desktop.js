import { $, failure } from './ui.js';
import { connect, api } from './client.js';

let session, attempt=0, timer, failures=0;
const status = text => $('#remote-status').textContent=text;
const retry = $('#retry');
async function attach(id,reconnecting) {
  retry.hidden = true;
  session?.disconnect();
  status(reconnecting?'Reconnecting…':'Connecting…');
  await connect();
  const {default:RFB} = await import('/novnc/core/rfb.js');
  if (id!==attempt) return;
  if (!reconnecting) await api('desktop',{action:'start'});
  const end = Date.now()+35000;
  while (Date.now()<end) {
    const {state} = await api('desktop');
    if (id!==attempt) return;
    if (state==='running') break;
    if (state==='off') {
      status('Session ended');
      retry.hidden=false;
      return;
    }
    if (state==='failed') throw new Error('Desktop startup failed. Start it again in the console.');
    status('Starting desktop…');
    await new Promise(resolve=>setTimeout(resolve,700));
  }
  if (id!==attempt) return;
  const {ticket} = await api('desktop',{action:'attach'});
  if (id!==attempt) return;
  const rfb = new RFB($('#display'), 'ws://'+location.host+'/api/desktop/socket',{
    wsProtocols:['binary',ticket],shared:true
  });
  session = rfb;
  rfb.scaleViewport = true;
  rfb.resizeSession = innerWidth >= 760;
  rfb.background = '#12212f';
  rfb.addEventListener('connect',()=>{
    if (attempt!==id) return;
    failures=0;
    status('Connected');
    $('#paste').disabled=false;
    rfb.focus();
  });
  rfb.addEventListener('disconnect',()=>{
    if (session === rfb) session = null;
    if (attempt!==id) return;
    $('#paste').disabled=true;
    reconnect();
  });
}
function reconnect() {
  retry.hidden=false;
  if (failures>=6) {status('Disconnected');return;}
  status('Reconnecting…');
  timer=setTimeout(()=>start(true),Math.min(8000,500*2**failures++));
}
function start(reconnecting=false) {
  clearTimeout(timer);
  const id=++attempt;
  attach(id,reconnecting).catch(error=>{
    if (id!==attempt) return;
    if (reconnecting && error instanceof TypeError) return reconnect();
    status('Unable to connect');
    failure(error);
    retry.hidden=false;
  });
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
retry.onclick=()=>{failures=0;start();};
start();
