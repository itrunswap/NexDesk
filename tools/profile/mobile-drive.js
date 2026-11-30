(async () => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const send = item => fetch('/qa/event',{method:'POST',body:JSON.stringify(item)});
  const until = async (check, label, timeout=45000) => {
    const untilAt=Date.now()+timeout;
    while(Date.now()<untilAt) {const val=await check();if(val)return val;await sleep(130);}
    throw Error(label);
  };
  const peers=[];
  try {
    const RT=window.RTCPeerConnection;
    window.RTCPeerConnection=class extends RT {constructor(...a) { super(...a); peers.push(this); }};
    await until(()=>document.querySelector('input[name=device]'),'no app entry');
    await send({phase:'idle'}); await sleep(14000);
    await send({phase:'connecting'});
    const cfg=await (await fetch('/qa/fixture')).json();
    const put=(el,value)=>{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(el,value);el.dispatchEvent(new Event('input',{bubbles:true}));};
    put(document.querySelector('input[name=device]'),cfg.device);
    put(document.querySelector('input[name=code]'),cfg.code);
    document.querySelector('button[type=submit]').click();
    await until(()=>{
      const d=document.querySelector('[role=dialog]');
      if(d?.querySelector('code')?.textContent!==cfg.identity)return false;
      d.querySelector('.primary').click();return true;
    },'pairing identity prompt');
    const video=await until(()=>{const v=document.querySelector('video');return v?.videoWidth && v},'no decoded video',65000);
    if(document.querySelector('#session-menu')?.hidden) document.querySelector('.session-trigger')?.click();
    const pick=async(label,val)=>{
      const s=await until(()=>[...document.querySelectorAll('#session-menu label')].find(l=>l.firstChild.textContent.trim()===label)?.querySelector('select:not(:disabled)'),label);
      s.value=val;s.dispatchEvent(new Event('change',{bubbles:true}));
      await until(()=>!s.disabled && s.value===val,label+' acknowledgement');
    };
    await pick('画质','clear');
    await pick('传输分辨率上限','full_hd');
    await until(()=>video.videoWidth===1920 && video.videoHeight===1080,'no confirmed 1080p');
    for(const motion of ['static','scroll']){
      const phase=motion+'-1080';await send({phase,motion});
      for(let i=0;i<10;i++){
        const stats=await peers[peers.length-1].getStats();
        const r=[...stats.values()].find(x=>x.type==='inbound-rtp' && (x.kind==='video'||x.mediaType==='video'));
        if(r) await send({observation:phase,width:video.videoWidth,height:video.videoHeight,frames:r.framesDecoded,bytes:r.bytesReceived,decoder:r.decoderImplementation||stats.get(r.codecId)?.mimeType});
        await sleep(2000);
      }
    }
    peers.forEach(p=>p.close());await send({phase:'disconnected'});await sleep(12000);await send({phase:'done'});
  } catch (err) {
    const p=peers[peers.length-1];
    if(p){
      let inbound;
      try{inbound=[...(await p.getStats()).values()].find(x=>x.type==='inbound-rtp' && (x.kind==='video'||x.mediaType==='video'));}catch{}
      await send({diagnostic:'peer',ice:p.iceConnectionState,connection:p.connectionState,
        frames:inbound?.framesDecoded||0,bytes:inbound?.bytesReceived||0,width:document.querySelector('video')?.videoWidth||0});
    }
    await send({failure:String(err.message).slice(0,160)});
  }
})();
