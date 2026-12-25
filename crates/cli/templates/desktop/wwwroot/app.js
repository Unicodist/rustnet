const nameInput = document.querySelector("#name");
const greeting = document.querySelector("#greeting");

document.querySelector("#form").addEventListener("submit", async (event) => {
  event.preventDefault();
  try {
    // Calls the function that main.rs registers with app.handle("greet", ...).
    greeting.textContent = await rustnet.invoke("greet", nameInput.value);
  } catch (error) {
    greeting.textContent = error.message;
  }
});
