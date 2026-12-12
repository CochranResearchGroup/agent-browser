// Run the ignored Rust workflow against a synthetic recording owner. Optional
// real-model mode accepts only a locally configured inference endpoint.
// For a new fixture, encode successive red and green full-screen frames with
// ffmpeg's color+concat filters. Use flite to speak "Choose the green tab" into
// an Opus WebM track. The native Remote View tab-change fixture also works.
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const { spawn, execFileSync } = require('node:child_process');

const digest = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const actor = 'teaching-test-operator';
const uuid = crypto.randomUUID();
const recordingId = crypto.randomBytes(16).toString('hex');
const grant = crypto.randomBytes(32).toString('hex');

function frameColor(image) {
  const data = Buffer.from(image.image_url.url.split(',')[1], 'base64');
  const pixels = execFileSync('ffmpeg', ['-nostdin','-v','error','-i','pipe:0','-vf','scale=12:8','-pix_fmt','rgb24','-threads','1','-f','rawvideo','pipe:1'], { input: data });
  let red = 0, green = 0;
  for (let i = 0; i < pixels.length; i += 3) {
    const [r,g,b] = pixels.subarray(i, i + 3);
    if (r > 80 && r > 2.2*g && b < 80) red++;
    if (g > 85 && g > 2.2*r && b < 95) green++;
  }
  return red >= 5 ? 'red' : green >= 5 ? 'green' : 'other';
}

async function main() {
  const [binary,video,audio] = process.argv.slice(2);
  assert(binary && video && audio, 'Usage: node scripts/test-teaching-job-workflow.cjs <Rust test binary> <synthetic red-to-green WebM> <synthetic green-tab narration WebM>');
  const artifacts = { 'video.webm': fs.readFileSync(video), 'audio.webm': fs.readFileSync(audio) };
  const real = process.env.AGENT_BROWSER_TEST_TEACH_REAL_MODEL === '1';
  if (real) {
    const model = new URL(process.env.AI_GATEWAY_URL);
    assert(['127.0.0.1','localhost','[::1]'].includes(model.hostname), 'Use an isolated loopback vision model for this synthetic acceptance check.');
  }
  const reteach = process.env.AGENT_BROWSER_TEST_TEACH_RETEACH === '1';
  let syntheses = 0, observed = 0;
  const ownerManifest = {
    recordingId, owner: actor, desktopId:'viewing', state:'complete', audioRecorded:true,
    videoSha256:digest(artifacts['video.webm']), audioSha256:digest(artifacts['audio.webm']),
    durationMs:9522, finalizedAtUnixMs:1,
    start:{slot:23,generation:35,context:{application:'agent-browser',taskId:uuid,sessionId:uuid}},
  };
  const ownerChunks = new Map();
  const server = http.createServer(async (req,res) => {
    const send = (data,status=200) => {
      res.writeHead(status, {'Content-Type':'application/json'});
      res.end(JSON.stringify(data));
    };
    try {
      const buffers = [];
      for await (const buf of req) buffers.push(buf);
      const body = JSON.parse(Buffer.concat(buffers));
      if (req.url === '/v1/recording-access') {
        assert.equal(req.headers.authorization, 'Bearer '+grant);
        assert.equal(body.recordingId, recordingId);
        if (!body.artifact) return send({recordings:[ownerManifest]});
        const { artifact,offset,length } = body;
        assert(Object.hasOwn(artifacts,artifact));
        const bytes = artifacts[artifact];
        // Force multiple scoped reads even for a short, compressed native clip.
        const chunk = bytes.subarray(offset,offset+Math.min(length,8192));
        const nextOffset = offset+chunk.length;
        ownerChunks.set(artifact,(ownerChunks.get(artifact)||0)+1);
        return send({recordingId,artifact,offset,size:bytes.length,nextOffset,
          sha256:digest(chunk),eof:nextOffset===bytes.length,base64:chunk.toString('base64')});
      }
      assert(!real);
      assert.equal(req.url, '/v1/chat/completions');
      assert.equal(body.tool_choice, 'none');
      assert(!body.tools);
      const parts = body.messages[1].content;
      const images = parts.filter(part=>part.type==='image_url');
      let result;
      if (images.length) {
        const colors = images.map(frameColor);
        assert(colors.indexOf('red') >= 0 && colors.indexOf('green') > colors.indexOf('red'));
        observed++;
        result = {observations:'The recording moves from a red tab to a green tab.'};
      } else {
        const evidence = JSON.parse(parts[0].text);
        assert.match(evidence.narration, /green/i);
        assert.match(evidence.observations.join(' '), /green/);
        ++syntheses;
        if (reteach) {
          assert.match(evidence.workingProcedure.steps[0].action,/red/i);
          assert.match(evidence.narration,/red/i);
          assert.equal(evidence.workingProcedure.revision,1);
          result={name:'Choose result tab',goal:'Open the result tab',steps:[{action:'Choose green',expectedResult:'Green page appears'}],question:'Should the recording’s green tab replace the working red tab?',materialConflict:true};
          return send({choices:[{message:{content:JSON.stringify(result)},finish_reason:'stop'}]});
        }
        if (syntheses === 1) return send({error:'synthetic outage'},503);
        if (syntheses === 3) {
          assert.equal(evidence.answers[0].answer, 'Use the green tab.');
          assert(evidence.existingProcedure);
        }
        result={name:'Select the result tab',goal:'Open the indicated tab',
          steps:[{action:'Choose the green tab',expectedResult:'The green page is visible'}],
          question:syntheses===2?'Should the green tab always be selected?':null};
      }
      send({choices:[{message:{content:JSON.stringify(result)},finish_reason:'stop'}]});
    } catch(error) {
      console.error(error.message);
      send({error:'fixture assertion failed'},500);
    }
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'teaching-job-test-'));
  try {
    const origin = 'http://127.0.0.1:'+server.address().port;
    const file = path.join(root,'fixture.json');
    fs.writeFileSync(file,JSON.stringify({
      begin:{operation:'begin_capture',draftId:uuid,slot:23,generation:35,desktopId:'synthetic',tabId:'synthetic-tab',site:'https://example.test/start'},
      attach:{operation:'attach_capture',draftId:uuid,recordingId,narrated:true,accessToken:grant},
    }),{mode:0o600});
    const env = {...process.env,TMPDIR:root,AGENT_BROWSER_REMOTE_VIEW_ORIGIN:origin,
      AGENT_BROWSER_TEST_TEACH_JOB:file,RUST_MIN_STACK:'16777216'};
    delete env.AGENT_BROWSER_TEST_ALLOW_LIVE_HOME;
    if (!real) Object.assign(env,{AI_GATEWAY_URL:origin,AI_GATEWAY_API_KEY:'test-key',AI_GATEWAY_MODEL:'fixture-model'});
    const test = spawn(binary,['--ignored','teaching_jobs_workflow_from_stop_with_narration_failure_and_answer','--test-threads=1','--nocapture'],{stdio:'inherit',env});
    const status = await new Promise((resolve,reject)=>{test.once('error',reject);test.once('exit',resolve);});
    assert.equal(status,0);
    assert(ownerChunks.get('video.webm') > 1 && ownerChunks.get('audio.webm') > 1);
    if (!real) {assert.equal(syntheses,reteach?1:3);assert.equal(observed,1);}
    if (reteach) console.log('Verified both saved tracks, active-guide continuity, conflict resolution and recovery.');
    else console.log('Verified both saved tracks and '+(real?'real-model publication.':'retry, answer, and publication from one visual interpretation.'));
  } finally {
    await new Promise(resolve=>server.close(resolve));
    fs.rmSync(root,{recursive:true,force:true});
  }
}

main().catch(error=>{console.error(error.message);process.exitCode=1;});
