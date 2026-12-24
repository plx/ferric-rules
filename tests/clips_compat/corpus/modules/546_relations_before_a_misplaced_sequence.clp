; As with every error, the relations that CLIPS has read before it stay declared.
(defglobal ?*g* = (create$ 1 2))
(deftemplate item (slot n))
(deftemplate dynamic (slot n) (slot m (default-dynamic $?*g*)))
