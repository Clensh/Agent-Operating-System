import { $ } from './ui.js';
import { connect } from './client.js';

export function signIn(message) {
  document.title='Connect · Agent OS';
  $('#confirm-stop').close();
  $('#login-message').textContent=message;
  $('#login').hidden=false;
  const input=$('#access-code');
  const button=$('#grant-form button');
  $('#grant-form').onsubmit=async event=>{
    event.preventDefault();
    const code=input.value.trim();
    input.value='';
    if (button.disabled || !code) return;
    button.disabled=true;
    try {
      await connect(code);
      location.reload();
    } catch (error) {
      $('#login-message').textContent=error.message;
      button.disabled=false;
      input.focus();
    }
  };
}
