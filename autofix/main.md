This report is not a stranger's. The program that started you wrote it: what it names is red in the complete run of `main`, twice, and nobody
has repaired it yet. The log of it and the newest commits stand below too. Most often two changes that were each good do not fit
together, or a slow test was not run for a change that breaks it.

- Find out which side is wrong, the program or the test. The program is, unless a commit, a note or upstream says that it now does this on
  purpose. "The test is red" is no reason to change the test.
- A test follows such a purpose by expecting the new behaviour just as exactly. It never proves less: no longer wait, no wider bound, no case
  left out, no list of exceptions made longer to be quiet.
- The red test is the test of this repair. Another one is needed only when it would not say what was broken.
- When it can only be the machine or the network, or it is red now and then because the test itself depends on time, say so and repair that
  cause if it is in the files. Else change nothing.
- The tests named here keep their names: the merge waits for each of them to pass.
- After you, all tests run on the repair, and it is merged only when what is named here is green.
