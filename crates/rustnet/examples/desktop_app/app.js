const text = document.querySelector("#text");
const error = document.querySelector("#error");
const list = document.querySelector("#notes");

function show(notes) {
  list.replaceChildren(
    ...notes.map((note) => {
      const item = document.createElement("li");
      const remove = document.createElement("button");
      remove.textContent = "Remove";
      remove.addEventListener("click", () => rustnet.invoke("remove-note", note.id));
      // `append` with a string adds text, never HTML.
      item.append(note.text, remove);
      return item;
    }),
  );
}

document.querySelector("#form").addEventListener("submit", async (event) => {
  event.preventDefault();
  try {
    await rustnet.invoke("add-note", text.value);
    text.value = "";
    error.textContent = "";
  } catch (e) {
    error.textContent = e.message;
  }
});

document.querySelector("#window").addEventListener("click", () => rustnet.invoke("new-window"));

rustnet.on("notes-changed", show);
rustnet.invoke("notes").then(show);
