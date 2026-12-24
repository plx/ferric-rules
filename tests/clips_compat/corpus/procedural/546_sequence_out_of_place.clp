; $?*g* is an argument of an ordinary call, and nothing else.
(defglobal ?*g* = (create$ 1 2))
(deftemplate t (slot a) (multislot m))
(deftemplate dynamic (slot n) (multislot m (default-dynamic $?*g*)))
(defrule start => (assert (t (m (create$ $?*g* 3))) (dynamic (m 4))) (printout t (+ $?*g*) crlf))
