; The fields of a multislot default count too.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (multislot copy (default 1 ?*a*)) (slot n))
(deffacts seed (pair (n 2)))
