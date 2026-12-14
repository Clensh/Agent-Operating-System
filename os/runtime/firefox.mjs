// Short-lived WebDriver BiDi transport. Each invocation gets its own profile
// and private loopback port. Never connect to the operator's browser.
import {spawn} from 'node:child_process';
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {once} from 'node:events';

const binary = '/usr/bin/firefox-esr';
async function connect(profile, child, signal) {
    const until = Date.now()+15000;
    while (Date.now() < until) {
        signal.throwIfAborted();
        if (child.exitCode != null || child.signalCode) throw Error('Firefox exited during startup');
        let data;
        try {
            data = JSON.parse(await readFile(profile+'/WebDriverBiDiServer.json','utf8'));
        } catch (e) {
            if (e.code !== 'ENOENT' && !(e instanceof SyntaxError)) throw e;
            await delay(50);
            continue;
        }
        const port = data.ws_port;
        if (!Number.isInteger(port) || port < 1 || port > 65535) throw Error('Invalid browser port');
        const socket = new WebSocket('ws://127.0.0.1:'+port+'/session');
        await once(socket,'open',{signal:AbortSignal.any([signal,AbortSignal.timeout(4000)])});
        return socket;
    }
    throw Error('Firefox startup timed out');
}

function transport(socket,signal) {
    let count = 0;
    return async (method,params={}) => {
        signal.throwIfAborted();
        const id = ++count;
        const request = new AbortController();
        const bound = AbortSignal.any([signal,AbortSignal.timeout(15000),request.signal]);
        try {
            return await new Promise((resolve,reject) => {
                bound.addEventListener('abort',()=>reject(Error('Browser request timed out or interrupted')), {once:true});
                for (const event of ['close','error']) {
                    socket.addEventListener(event,()=>reject(Error('Browser disconnected')), {signal:bound});
                }
                socket.addEventListener('message', e => {
                    let msg;
                    try { msg=JSON.parse(e.data); }
                    catch { return reject(Error('Invalid browser response')); }
                    if (msg.id !== id) return;
                    if (msg.type === 'success') resolve(msg.result);
                    else reject(Error(method+' failed ('+msg.error+')'));
                },{signal:bound});
                socket.send(JSON.stringify({id,method,params}));
            });
        } finally {
            request.abort();
        }
    };
}

async function stop(child) {
    if (!child?.pid) return;
    const kill = sig => {
        try { process.kill(-child.pid,sig); }
        catch (e) { if (e.code !== 'ESRCH') throw e; }
    };
    if (child.exitCode == null && !child.signalCode) {
        const ended=once(child,'exit');
        kill('SIGTERM');
        const timer=globalThis.setTimeout(()=>kill('SIGKILL'),1500);
        try { await ended; } finally {clearTimeout(timer);}
    }
    kill('SIGKILL');
}

export async function session(callback) {
    const profile = await mkdtemp('/tmp/aos-web-');
    const interrupted = new AbortController();
    const interrupt = ()=>interrupted.abort();
    process.once('SIGINT',interrupt);
    process.once('SIGTERM',interrupt);
    const signal = AbortSignal.any([interrupted.signal,AbortSignal.timeout(60000)]);
    let child, socket;
    try {
        await writeFile(profile+'/user.js',[
            'user_pref("browser.shell.checkDefaultBrowser",false);',
            'user_pref("browser.startup.page",0);',
            'user_pref("browser.aboutwelcome.enabled",false);',
            'user_pref("datareporting.healthreport.uploadEnabled",false);',
            'user_pref("browser.tabs.warnOnClose",false);',
            'user_pref("dom.ipc.processCount",2);',
        ].join('\n'));
        child = spawn(binary,['--headless','--no-remote','--profile',profile,'--remote-debugging-port','0','about:blank'],{
            detached:true, stdio:'ignore',
            env:{HOME:profile,PATH:'/usr/bin:/bin',LANG:'C.UTF-8',MOZ_HEADLESS:'1',NO_AT_BRIDGE:'1'}
        });
        await once(child,'spawn');
        socket=await connect(profile,child,signal);
        const call=transport(socket,signal);
        await call('session.new',{capabilities:{alwaysMatch:{}}});
        const {contexts:[{context}]} = await call('browsingContext.getTree',{maxDepth:0});
        return await callback(context,call,signal);
    } finally {
        socket?.close();
        try { await stop(child); }
        finally {
            await rm(profile,{recursive:true,force:true,maxRetries:3});
            process.off('SIGINT',interrupt);
            process.off('SIGTERM',interrupt);
        }
    }
}
