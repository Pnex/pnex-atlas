# An Atlas start on a slow disk blocks a Kubernetes node (2026-12-29)

## Summary

An upgrade of Atlas on a small cluster blocked one node. The node was `Ready`, but it did not start or stop a pod. The two nodes had one SATA SSD with no DRAM each. MicroK8s, its database and all the applications used this disk. We made the same fault again on a VM, and D152 corrects it.

## Method

1. We installed MicroK8s 1.36.2 on a VM. Its disk had a limit of speed (`nbdkit`) and a delay of 5 ms for each write.
2. We started Atlas with the data of the world and an empty Cache. It had 1 GB of memory and `PNEX_ATLAS_COPY_SPEED=10MB`.
3. After 20 s, we decreased the speed of the disk to 3 MB/s for 75 s. We wrote to the Kubernetes API each second.
4. We set the disk to its full speed. Then we deleted Atlas and looked at the pod for 50 s.
5. We restarted the database of Kubernetes between the tests.

## Results

| Version | Longest write to the API | Errors of the database | The node still stops a pod |
|---|---|---|---|
| 0.2.27, test 1 | 6.9 s | 3 | no |
| 0.2.27, test 2 | 19.5 s | 13 | no |
| With D152, test 1 | 0.8 s | 0 | yes, after 6 s |
| With D152, test 2 | 1.5 s | 0 | yes, after 6 s |

- With a disk of 10 MB/s or more, version 0.2.27 did not block the node.
- The fault stays when the disk is fast again. A restart of `kubelite` only is not sufficient. A restart of `k8s-dqlite` and `kubelite` corrected the node.

## Upgrade with a Cache that stays

We used `cache.persistent: true` of the chart, the world and a limit of 46 GB. The new pod used the volume of the old pod.

| Disk | Ready after | Read | Written | Longest write to the API |
|---|---|---|---|---|
| 200 MB/s | 23 s | 3.4 GB | 20 MB | 0.7 s |
| 30 MB/s for the reads and the writes | 119 s | not measured | 34 MB | 27 s, and `kubelite` restarted |

- A new pod with an empty Cache writes about 45 GB.
- With a disk that also reads slowly, the first searches of the start can stop Kubernetes. D152 does not limit the reads.

## Not checked

- The load of the first long routes. The Tiles of the Router keep their own limit (D129).
- A cluster with two nodes and other applications.
