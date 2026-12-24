; An assertion within a field is checked as well.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (slot copy (default ?*a*)))
(deffacts seed (seen (assert (pair))))
