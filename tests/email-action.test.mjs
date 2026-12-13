import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {API_KEY, ENDPOINT, parseAction, confirmCode} from '../demo/auth/verify.js';

const code='invented-code-for-disposable-tests';
const link=`https://muhameho.github.io/Muisland/auth/?mode=verifyEmail&oobCode=${code}&apiKey=${API_KEY}`;
test('verification accepts only the intended project and action',()=>{
  assert.equal(parseAction(link).code,code);
  for(const suffix of ['&mode=resetPassword','&oobCode=second-code','&apiKey=another-project']) assert.equal(parseAction(link+suffix).code,null);
  assert.equal(parseAction(link.replace('verifyEmail','resetPassword')).code,null);
  assert.equal(parseAction(link.replace(API_KEY,'untrusted-project')).code,null);
  assert.equal(parseAction('https://example.com/?mode=verifyEmail&oobCode=short').code,null);
  assert.equal(parseAction(link.replace(code,'bad%0Acode-that-is-long-enough')).code,null);
});
test('language and safe previews do not apply a code',()=>{
  assert.equal(parseAction(link+'&lang=ar-EG').language,'ar');
  assert.equal(parseAction(link,'ar').language,'ar');
  assert.equal(parseAction(link+'&preview=success').preview,null);
  assert.equal(parseAction('https://example.com/?preview=success').code,null);
  assert.equal(parseAction('https://example.com/?preview=success').preview,'success');
});
test('other template actions use only the official project handler without continuation redirects',()=>{
  const other=parseAction(link.replace('verifyEmail','resetPassword')+'&continueUrl=https://evil.example/');
  assert.equal(other.code,null);
  const target=new URL(other.fallback);
  assert.equal(target.origin,'https://muisland-3ddb8.firebaseapp.com');
  assert.equal(target.pathname,'/__/auth/action');
  assert.equal(target.searchParams.get('mode'),'resetPassword');
  assert.equal(target.searchParams.get('oobCode'),code);
  assert.equal(target.searchParams.has('continueUrl'),false);
  assert.equal(parseAction(link.replace(API_KEY,'untrusted-project').replace('verifyEmail','resetPassword')).fallback,null);
});
test('confirmation sends only the one-time code to the pinned Firebase endpoint',async()=>{
  let calls=0;
  const state=await confirmCode(code,async(url,options)=>{
    calls++;
    assert.equal(url,ENDPOINT);
    assert.equal(options.method,'POST');
    assert.equal(options.credentials,'omit');
    assert.equal(options.referrerPolicy,'no-referrer');
    assert.deepEqual(JSON.parse(options.body),{oobCode:code});
    return {ok:true,json:async()=>({emailVerified:true,email:'fixture@example.com'})};
  });
  assert.equal(calls,1);
  assert.equal(state,'success');
});
test('expired, failed, unverified and offline results are not presented as success',async()=>{
  const error=(message,status=400)=>async()=>({ok:false,status,json:async()=>({error:{message}})});
  assert.equal(await confirmCode(code,error('EXPIRED_OOB_CODE')),'expired');
  assert.equal(await confirmCode(code,error('INVALID_OOB_CODE')),'expired');
  assert.equal(await confirmCode(code,error('USER_DISABLED')),'failed');
  assert.equal(await confirmCode(code,error('BUSY',429)),'network');
  assert.equal(await confirmCode(code,async()=>({ok:true,json:async()=>({emailVerified:false})})),'failed');
  assert.equal(await confirmCode(code,async()=>{throw new Error('offline');}),'network');
});
test('page excludes external scripts, referrers, password fields and arbitrary redirects',async()=>{
  const html=await readFile(new URL('../demo/auth/index.html',import.meta.url),'utf8');
  const js=await readFile(new URL('../demo/auth/verify.js',import.meta.url),'utf8');
  assert.match(html,/name="referrer" content="no-referrer"/);
  assert.doesNotMatch(html,/<script[^>]+src="https?:/i);
  assert.doesNotMatch(html,/type="password"/i);
  assert.match(js,/history\.replaceState/);
  assert.doesNotMatch(js,/params\.get\(['"]continueUrl/);
});
