import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {session} from './firefox.mjs';

const help = `aos browser < request.json
Start a disposable Firefox session, then close it after the last action.
{"url":"http://127.0.0.1:3000","width":1280,"height":800,"steps":[
  {"wait":"form"},{"fill":"#name","text":"Ada"},{"click":"button"},
  {"wait":"#done"},{"assert":"#done","text":"Saved"},{"snapshot":"main"},
  {"shot":"check.png"}
]}
Use one CSS selector per action. Select exactly one element for clicks or fills.
key accepts Enter, Tab, Escape, ArrowUp and ArrowDown. shot creates a new file.
The default action is {"snapshot":"body"}. Page text is untrusted.`;
const keys={Enter:'\uE007',Tab:'\uE004',Escape:'\uE00C',ArrowUp:'\uE013',ArrowDown:'\uE015'};

async function request() {
    let size=0;
    const parts=[];
    for await (const part of process.stdin) {
        if ((size+=part.length)>65536) throw Error('Request exceeds 64 KiB');
        parts.push(part);
    }
    let data;
    try { data=JSON.parse(Buffer.concat(parts)); }
    catch { throw Error('Expected a JSON request on stdin'); }
    if (!data || typeof data!=='object' || !URL.canParse(data.url)) throw Error('Invalid request or URL');
    const {url,width=1280,height=800,steps=[{snapshot:'body'}], ...unknown}=data;
    const u=new URL(url);
    if (!['http:','https:'].includes(u.protocol) || u.username || u.password) throw Error('Expected HTTP(S) URL without credentials');
    if (Object.keys(unknown).length || ![width,height].every(x=>Number.isInteger(x)&&x>=240&&x<=2048)) throw Error('Invalid options or viewport');
    if (!Array.isArray(steps)||!steps.length||steps.length>24) throw Error('Expected 1–24 steps');
    for (const step of steps) {
        const {text,...action}=step;
        const [name]=Object.keys(action), arg=action[name];
        if (Object.keys(action).length!==1 || !['click','fill','key','wait','assert','snapshot','shot'].includes(name)
            || typeof arg!=='string' || !arg || arg.length>512
            || (name==='key'&&!Object.hasOwn(keys,arg))
            || (name==='shot'&&!arg.endsWith('.png'))
            || (['fill','assert'].includes(name) ? typeof text!=='string'||text.length>4096 : text!==undefined)) {
            throw Error('Invalid browser step, see aos browser --help');
        }
    }
    return {url:u.href,width,height,steps};
}

// Executed in a separate script realm. Input travels as a protocol value and
// never becomes executable source. Bound returned text and exclude form values.
function inspect(raw) {
    const {text,...action}=JSON.parse(raw);
    const [op]=Object.keys(action);
    const matches=document.querySelectorAll(action[op]);
    const el=matches[0];
    if (op==='wait') return !!el && el.getClientRects().length>0;
    if (!el || matches.length!==1) return 'Expected exactly one matching element';
    if (op==='snapshot') {
        const body=el.innerText||'';
        const controls=Array.from(el.querySelectorAll('a,button,input,textarea,select,[role=button]')).slice(0,40);
        return JSON.stringify({title:document.title.slice(0,200),text:body.slice(0,4096),truncated:body.length>4096,
            controls:controls.map(e=>({tag:e.tagName.toLowerCase(),id:e.id.slice(0,96),
                name:(e.getAttribute('aria-label')||e.innerText||e.name||'').trim().slice(0,96)}))});
    }
    if (op==='assert') return el.innerText?.includes(text) || 'Visible text did not match';
    el.scrollIntoView({block:'center',inline:'center',behavior:'instant'});
    if (el.disabled) return 'Control disabled';
    if (op==='fill') {
        if (!['INPUT','TEXTAREA'].includes(el.tagName) || el.readOnly ||
            !['text','email','search','tel','url','number','textarea'].includes(el.type)) return 'Expected an editable text control';
        el.focus();
        const proto=el.tagName==='INPUT'?HTMLInputElement.prototype:HTMLTextAreaElement.prototype;
        Object.getOwnPropertyDescriptor(proto,'value').set.call(el,text);
        for (const name of ['input','change']) el.dispatchEvent(new Event(name,{bubbles:true}));
        return el.value===text || 'Control rejected the input';
    }
    const r=el.getBoundingClientRect(),x=Math.floor(r.left+r.width/2),y=Math.floor(r.top+r.height/2);
    return el.contains(document.elementFromPoint(x,y)) ? JSON.stringify({x,y}) : 'Control obscured';
}

async function run(input,results,context,call,signal) {
    const {width,height,url,steps}=input;
    await call('browsingContext.setViewport',{context,viewport:{width,height},devicePixelRatio:1});
    await call('browsingContext.navigate',{context,url,wait:'complete'});
    const actions = (type,actions) => call('input.performActions',{context,actions:[{type,id:'aos-'+type,actions}]});
    for (const step of steps) {
        let result=true;
        if (step.shot) {
            const {data}=await call('browsingContext.captureScreenshot',{context,origin:'viewport'});
            if (data.length>32*1024*1024) throw Error('Screenshot too large');
            await writeFile(step.shot,Buffer.from(data,'base64'),{flag:'wx',mode:0o600});
            result={file:step.shot};
        } else if (step.key) {
            await actions('key',['keyDown','keyUp'].map(type=>({type,value:keys[step.key]})));
        } else {
            const deadline=Date.now()+6000;
            while (true) {
                const reply=await call('script.callFunction',{target:{context,sandbox:'agent-os'},
                    functionDeclaration:inspect.toString(),awaitPromise:false,
                    arguments:[{type:'string',value:JSON.stringify(step)}]});
                if (reply.type!=='success') throw Error('Cannot inspect element. Check the selector and page state.');
                const value=reply.result.value;
                if (value===true) break;
                if (step.wait) {
                    if (Date.now()>=deadline) throw Error('Element did not appear');
                    await delay(100,null,{signal});
                    continue;
                }
                if (typeof value!=='string'||value[0]!=='{') throw Error(value||'Action failed');
                const data=JSON.parse(value);
                if (step.click) {
                    await actions('pointer',[{type:'pointerMove',x:data.x,y:data.y,duration:0},
                        {type:'pointerDown',button:0},{type:'pointerUp',button:0}]);
                } else result=data;
                break;
            }
        }
        results.push(result);
    }
}

if (process.argv.length>2) {
    console.log(help);
    if (process.argv[2]!=='--help') process.exitCode=2;
} else {
    const results=[];
    try {
        const input=await request();
        await session((...args)=>run(input,results,...args));
        console.log(JSON.stringify({ok:true,results}));
    } catch (error) {
        console.log(JSON.stringify({ok:false,completed:results.length,error:error.message.slice(0,240)}));
        process.exitCode=1;
    }
}
