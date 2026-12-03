Trellis OS

code name: Zen Zero

> This is the seed document. The living documents are:
> [vision.md](../vision.md) · [spec.md](../spec.md) · [guide.md](../guide.md)

purpose:
========
A new federated os. I want it to be able to run on anything we can create a hardware controller for. I want to build it on solid principals.

History:
========
I started working on this in my first year (1999) of the Computer Technician / Analyst course (in my last semester I switched programs and graduated as a Computer Programmer in 2003). It started with frustration at windows. I was forced to work with Windows in college because thats what the industry wanted. I had already been using linux since 1994 but Linux was esoteric and not very user friendly at that point. So I asked the question: what would I want in an operating system? What was the ultimate OS to me? 
The answer was: an os that helps me to not be attached to a device, an os that helps me when I need help and doesn't interupt me when I am on a roll. A system that just works. 
At one point I decided that the os in star trek (tng) was a pretty good example. It lights a path for each crew member to follow to thier individual quarters, if they have a question they just ask. If they want to access a file they ask. Files are key to presence of the person who owns it (transient biometric profiles).
I revisited the idea again in 2010 when I had the opourtunity to relearn some assembly language and start learning about bootloader code. It was at that point that I thought it would be possible to create a system that created itself, by rewriting components repeatedly and testing and learning until it could (for instance: reverse engineer any new technological resource and create drivers for it). I just didn't have the skills to write it.  
2016 is when I started looking at QEMU and virtual machines and I came back to the idea, this time I thought through the initial instalation process and what the UI could possibly be like. A kernel that discovers the resources in its context and registers them as either as known and initiates them or unknown and begins investigating them for reverse engineering. I pictured basic output on a monitor at first but as resources are identified and drivers created or installed the UI becomes more rich. Perhaps there are audio notifications or even speach and speach recognition.

The User
========
One thing I became convinced of was that the OS UI presents a metaphore that can dictate the progress and development of not only the os but the users. For instance Windows (and Mac) presented Desktops, folders, files these are office metaphores, unix presented pipes: a plumbing metaphore. I decided that the metaphore should be based on the users preference. 
I think the purpose of technology is to make things more accessable to people. This is why we make tools. That means that an OS should support people in the most efficient and pragmatic way possible. 

Resources
=========
Everything is a resource. Not every reesource can be trusted (think a failing harddrive).

Federated
=========
Every device runs the same os and as the user moves physically the devices around them become a federated computer system all acting as one

Redundancy
==========
Data will be moving around the federated space. We should always question the trust-worthyness of a device, and even if that device has 100% trust maybe we should still have a backup somewhere incase we miscalculated.

Restorative Justice
===================
Restorative justice is a way of resolving issues (among humans) that focuses on repairing the harm and finding a path to bring the offender back into the community. It works by sitting all affected parties in a circle and following a set order: offender talks first and explains what occured, then the victim gets to say how they were affected, it goes around the circle and everyone gets to say what they feel and eventually an agreement is come to as to what need to be done to make things right. I like this process because it is about moving forward and growing.

Updates
=======
Updates are passed via the federation. if they are found to be untrustworthy they are not passed on, and an alert will be sent not to trust. mitigation starts immediately with the full support of the federation.

Bridges
=======
There could be apps for other os's that connect them to the federation.

Emulators
=========
Sometimes we might need to run an app from another OS.

The UI
======
The UI is adaptive depnding on the resources available. For instance if there is an area with 3 devices with audio outputable resources and a bluetooth speaker and a couple audio input resources you can make sound geospacial as in it could sould like its anywhere in the room. Video could be on any device you want it to be (or mulpiple devices).
The UI is informative (not silent when it is doing something) by default but can be silenced if needed.
It is bright and cheerie when it wants to be seen. It adapts to the user's moods and preferences.
