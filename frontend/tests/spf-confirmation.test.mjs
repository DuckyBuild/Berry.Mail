import {test} from "node:test";
import assert from "node:assert/strict";
import {get} from "svelte/store";
import {confirmSenders,isConfirmed,spfConfirmations} from "../src/domains/spfConfirmation.ts";

test("wizard and details share consent only for the same domain and sending addresses",()=>{
  const plan={domain:"example.org",delivery_mode:"direct_mx",records:[{kind:"A",value:"192.0.2.1"}]};
  confirmSenders(1,plan,true);
  const confirmed=(id,settings)=>isConfirmed(get(spfConfirmations),id,settings);
  assert.ok(confirmed(1,plan));
  assert.ok(!confirmed(2,plan));
  assert.ok(!confirmed(1,{...plan,delivery_mode:"relay"}));
  assert.ok(!confirmed(1,{...plan,records:[{kind:"A",value:"192.0.2.2"}]}));
  confirmSenders(1,plan,false);
  assert.ok(!confirmed(1,plan));
});
