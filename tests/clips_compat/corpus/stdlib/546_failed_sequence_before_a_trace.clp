; The notices come where the expansions fail, also if a trace of a fact is written in between.
(deftemplate x (slot v))
(defglobal ?*one* = 1)
(deffunction say (?t) (printout t ?t crlf) (create$))
(defrule r
   =>
   (watch facts)
   (printout t (or TRUE (expand$ (say a)) $?*one* (expand$ (progn (assert (x (v 1))) (create$)))
                        $?*one* (expand$ (say b)) $?*one*) crlf)
   (unwatch facts))
