// Sign-in page. Posts the credentials as JSON; the server sets an HttpOnly session cookie.
const form = document.getElementById('login-form');
const errorBox = document.getElementById('login-error');
const submit = form.querySelector('button[type="submit"]');

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  errorBox.textContent = '';
  const data = new FormData(form);
  let resp;
  submit.disabled = true;
  try {
    resp = await fetch('/api/v1/auth/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      credentials: 'same-origin',
      body: JSON.stringify({ username: data.get('username'), password: data.get('password') }),
    });
  } catch {
    errorBox.textContent = 'The control service is unreachable.';
    return;
  } finally {
    submit.disabled = false;
  }
  if (resp.ok) {
    // Only an in-app route is accepted, so this cannot redirect elsewhere.
    // The fragment survives the server's redirect to /login; the API stores it otherwise.
    const returnTo = window.location.hash || (sessionStorage.getItem('returnTo') ?? '');
    sessionStorage.removeItem('returnTo');
    window.location.replace(/^#\/[\w\-./%?=&:,]*$/.test(returnTo) ? `/${returnTo}` : '/');
  } else if (resp.status === 429) {
    errorBox.textContent = 'Too many attempts. Wait a moment and try again.';
  } else {
    errorBox.textContent = 'Invalid username or password.';
  }
});
