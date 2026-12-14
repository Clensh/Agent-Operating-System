import { $ } from './ui.js';
import { connect } from './client.js';

export function signIn(message) {
  document.title='Connect · Agent OS';
  $('#confirm-stop').close();
  $('#login-message').textContent=message;
  $('#login').hidden=false;
  const input=$('#access-code');
  const button=$('#grant-form button');
  const prompt=text=>{
    $('#login-message').textContent=text;
    input.setAttribute('aria-invalid','true');
    input.focus();
  };
  input.oninvalid=event=>{
    event.preventDefault();
    prompt('Enter a one-time code to connect. Request one through your SSH tunnel.');
  };
  input.oninput=()=>input.removeAttribute('aria-invalid');
  $('#grant-form').onsubmit=async event=>{
    event.preventDefault();
    const code=input.value.trim();
    input.value='';
    if (button.disabled) return;
    if (!code) return prompt('Enter your one-time code.');
    button.disabled=true;
    try {
      await connect(code);
      location.reload();
    } catch (error) {
      button.disabled=false;
      prompt(error.message);
    }
  };
}
