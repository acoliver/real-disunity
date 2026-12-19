# Mesh draw with an instance count a buffer holds

A command buffer records a mesh draw whose instance count is in a compute buffer (disunity_offscreen_draw_mesh_indirect): a stored mesh, a material pass, the staged draw block, and the compute buffer and byte offset of five 32-bit words of indexed draw args that a kernel may have written on the GPU. The world refuses a dead buffer, an offset that is not a multiple of 4 and an offset that leaves fewer than 20 bytes in the buffer, and never reads the words.
